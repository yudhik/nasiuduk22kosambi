use std::{
    collections::{HashMap, HashSet},
    fmt,
    str::FromStr,
    time::Duration,
};

use axum::async_trait;
use chrono::{DateTime, FixedOffset, NaiveDate, Timelike};
use lettre::{
    message::{header::ContentType, Attachment, Mailbox, MultiPart, SinglePart},
    transport::smtp::authentication::Credentials,
    Address, AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
};
use sqlx::{FromRow, SqlitePool};
use tokio::sync::watch;

use crate::{
    auth::AuthUser,
    db::{begin_write_tx, format_date_dmy, format_wib_timestamp, now_wib, wib_offset},
    error::{AppError, AppResult},
    handlers::reports::build_daily_report_in_tx,
    models::{EmailReportLogItem, SmtpStatusInfo},
    report_pdf::{
        format_idr, generate_daily_report_pdf, DailyEmailReportBundle, PeakHourStatPdf,
    },
    AppState,
};

pub const MAX_RECIPIENTS: usize = 10;
const STALE_PENDING_SECONDS: i64 = 300;
const MANUAL_TEST_COOLDOWN_SECONDS: i64 = 30;
const MAX_TEST_PER_HOUR: i64 = 10;
const MAX_MANUAL_PER_DAY: i64 = 20;
const MAX_SCHEDULED_ATTEMPTS: i64 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmtpTlsMode {
    StartTls,
    Implicit,
}

impl SmtpTlsMode {
    pub fn as_str(self) -> &'static str {
        match self {
            SmtpTlsMode::StartTls => "starttls",
            SmtpTlsMode::Implicit => "implicit",
        }
    }
}

#[derive(Clone)]
pub struct SmtpConfig {
    pub host: String,
    pub port: u16,
    pub tls_mode: SmtpTlsMode,
    pub username: String,
    pub password: String,
    pub from_email: String,
    pub from_name: String,
}

impl fmt::Debug for SmtpConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SmtpConfig")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("tls_mode", &self.tls_mode)
            .field("username", &"[REDACTED]")
            .field("password", &"[REDACTED]")
            .field("from_email", &self.from_email)
            .field("from_name", &self.from_name)
            .finish()
    }
}

#[derive(Debug, Clone)]
pub enum SmtpConfigState {
    Configured(SmtpConfig),
    Unconfigured,
    Invalid(String),
}

impl SmtpConfigState {
    pub fn from_env() -> Self {
        let host = read_trimmed_env("SMTP_HOST");
        let port_raw = read_trimmed_env("SMTP_PORT");
        let tls_raw = read_trimmed_env("SMTP_TLS_MODE");
        let username = read_trimmed_env("SMTP_USERNAME");
        let password = std::env::var("SMTP_PASSWORD")
            .ok()
            .filter(|v| !v.trim().is_empty());
        let from_raw = read_trimmed_env("SMTP_FROM");
        let from_name = read_trimmed_env("SMTP_FROM_NAME")
            .unwrap_or_else(|| "NotaDigital - Nasi Uduk 22 Kosambi".to_string());

        let any_core_set = host.is_some() || username.is_some() || password.is_some() || port_raw.is_some() || tls_raw.is_some() || from_raw.is_some();
        if !any_core_set {
            return Self::Unconfigured;
        }

        let Some(host) = host else {
            return Self::Invalid("SMTP_HOST belum diisi pada file .env server.".into());
        };
        if host.len() > 253 || host.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return Self::Invalid("Nilai SMTP_HOST tidak valid.".into());
        }

        let port: u16 = match port_raw {
            Some(p) => match p.parse::<u16>() {
                Ok(n) if n > 0 => n,
                _ => return Self::Invalid("SMTP_PORT harus berupa angka port antara 1 sampai 65535.".into()),
            },
            None => 587,
        };

        let tls_mode = match tls_raw.as_deref().map(str::to_ascii_lowercase).as_deref() {
            None => {
                if port == 465 {
                    SmtpTlsMode::Implicit
                } else {
                    SmtpTlsMode::StartTls
                }
            }
            Some("starttls") => SmtpTlsMode::StartTls,
            Some("implicit") | Some("smtps") | Some("tls") => SmtpTlsMode::Implicit,
            Some(_) => {
                return Self::Invalid(
                    "SMTP_TLS_MODE hanya mendukung 'starttls' (port 587) atau 'implicit' (port 465)."
                        .into(),
                )
            }
        };

        let Some(username) = username else {
            return Self::Invalid("SMTP_USERNAME belum diisi pada file .env server.".into());
        };
        let Some(password) = password else {
            return Self::Invalid("SMTP_PASSWORD belum diisi pada file .env server.".into());
        };

        let from_email = from_raw.unwrap_or_else(|| username.clone()).to_ascii_lowercase();
        if Address::from_str(&from_email).is_err() {
            return Self::Invalid("Alamat email pengirim (SMTP_FROM / SMTP_USERNAME) tidak valid.".into());
        }

        let clean_from_name: String = from_name
            .chars()
            .filter(|c| !c.is_control())
            .take(100)
            .collect();

        Self::Configured(SmtpConfig {
            host,
            port,
            tls_mode,
            username,
            password,
            from_email,
            from_name: if clean_from_name.trim().is_empty() {
                "NotaDigital".to_string()
            } else {
                clean_from_name.trim().to_string()
            },
        })
    }

    pub fn is_configured(&self) -> bool {
        matches!(self, Self::Configured(_))
    }

    pub fn to_status_info(&self) -> SmtpStatusInfo {
        match self {
            Self::Configured(cfg) => SmtpStatusInfo {
                configured: true,
                status: "CONFIGURED".to_string(),
                message: format!(
                    "SMTP server siap ({}:{}, {}).",
                    cfg.host,
                    cfg.port,
                    cfg.tls_mode.as_str()
                ),
                host: Some(cfg.host.clone()),
                port: Some(cfg.port),
                tls_mode: Some(cfg.tls_mode.as_str().to_string()),
                from_address: Some(cfg.from_email.clone()),
            },
            Self::Unconfigured => SmtpStatusInfo {
                configured: false,
                status: "UNCONFIGURED".to_string(),
                message: "SMTP belum dikonfigurasi pada file .env server (/etc/nota-digital.env).".to_string(),
                host: None,
                port: None,
                tls_mode: None,
                from_address: None,
            },
            Self::Invalid(reason) => SmtpStatusInfo {
                configured: false,
                status: "INVALID".to_string(),
                message: reason.clone(),
                host: None,
                port: None,
                tls_mode: None,
                from_address: None,
            },
        }
    }
}

fn read_trimmed_env(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

#[derive(Debug, Clone)]
pub struct OutgoingEmail {
    pub to: Vec<String>,
    pub subject: String,
    pub body_text: String,
    pub attachment: Option<(String, Vec<u8>)>,
}

#[derive(Debug, Clone)]
pub struct EmailSendError {
    pub retryable: bool,
    pub message: String,
}

#[async_trait]
pub trait EmailSender: Send + Sync {
    async fn send(&self, smtp: &SmtpConfig, email: OutgoingEmail) -> Result<(), EmailSendError>;
}

pub struct LettreSmtpSender;

#[async_trait]
impl EmailSender for LettreSmtpSender {
    async fn send(&self, smtp: &SmtpConfig, email: OutgoingEmail) -> Result<(), EmailSendError> {
        let from_addr = Address::from_str(&smtp.from_email).map_err(|_| EmailSendError {
            retryable: false,
            message: "Alamat email pengirim SMTP tidak valid.".into(),
        })?;
        let from_mailbox = Mailbox::new(Some(smtp.from_name.clone()), from_addr);

        let clean_subject: String = email
            .subject
            .chars()
            .filter(|c| !c.is_control())
            .take(200)
            .collect();

        let mut builder = Message::builder()
            .from(from_mailbox)
            .subject(clean_subject);

        for rec in &email.to {
            let addr = Address::from_str(rec).map_err(|_| EmailSendError {
                retryable: false,
                message: format!("Alamat email penerima tidak valid: {rec}"),
            })?;
            builder = builder.to(Mailbox::new(None, addr));
        }

        let text_ct = ContentType::parse("text/plain; charset=utf-8")
            .unwrap_or(ContentType::TEXT_PLAIN);

        let message = match email.attachment {
            Some((filename, pdf_bytes)) => {
                let pdf_ct = ContentType::parse("application/pdf")
                    .map_err(|_| EmailSendError {
                        retryable: false,
                        message: "Content-Type PDF tidak valid.".into(),
                    })?;
                let text_part = SinglePart::builder()
                    .header(text_ct)
                    .body(email.body_text);
                let pdf_part = Attachment::new(filename).body(pdf_bytes, pdf_ct);
                builder
                    .multipart(MultiPart::mixed().singlepart(text_part).singlepart(pdf_part))
                    .map_err(|e| EmailSendError {
                        retryable: false,
                        message: sanitize_error_text(&format!("Gagal menyusun email PDF: {e}")),
                    })?
            }
            None => builder
                .header(text_ct)
                .body(email.body_text)
                .map_err(|e| EmailSendError {
                    retryable: false,
                    message: sanitize_error_text(&format!("Gagal menyusun isi email: {e}")),
                })?,
        };

        let creds = Credentials::new(smtp.username.clone(), smtp.password.clone());
        let transport_builder = match smtp.tls_mode {
            SmtpTlsMode::StartTls => AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&smtp.host),
            SmtpTlsMode::Implicit => AsyncSmtpTransport::<Tokio1Executor>::relay(&smtp.host),
        }
        .map_err(|e| EmailSendError {
            retryable: false,
            message: sanitize_error_text(&format!("Konfigurasi relay SMTP gagal: {e}")),
        })?;

        let mailer = transport_builder
            .port(smtp.port)
            .credentials(creds)
            .timeout(Some(Duration::from_secs(20)))
            .build();

        let send_fut = mailer.send(message);
        match tokio::time::timeout(Duration::from_secs(30), send_fut).await {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(err)) => {
                let is_perm = err.is_permanent();
                let raw = err.to_string();
                let lower = raw.to_ascii_lowercase();
                let is_auth = lower.contains("534")
                    || lower.contains("535")
                    || lower.contains("auth")
                    || lower.contains("credentials")
                    || lower.contains("username and password");
                let safe_msg = if is_auth {
                    "Autentikasi SMTP gagal (periksa SMTP_USERNAME dan App Password pada .env)."
                        .to_string()
                } else {
                    sanitize_error_text(&format!("Pengiriman SMTP gagal: {raw}"))
                };
                Err(EmailSendError {
                    retryable: !is_perm && !is_auth,
                    message: safe_msg,
                })
            }
            Err(_) => Err(EmailSendError {
                retryable: true,
                message: "Koneksi ke server SMTP timeout (lebih dari 30 detik).".into(),
            }),
        }
    }
}

pub fn rfc3339_wib(dt: DateTime<FixedOffset>) -> String {
    dt.with_timezone(&wib_offset())
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, false)
}

pub fn sanitize_error_text(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed.chars().take(280).collect()
}

pub fn validate_send_time_wib(raw: &str) -> AppResult<String> {
    let trimmed = raw.trim();
    let bytes = trimmed.as_bytes();
    if bytes.len() != 5 || bytes[2] != b':' {
        return Err(AppError::Validation(
            "Format jam kirim WIB harus JJ:MM (contoh: 23:30).".into(),
        ));
    }
    let hh = trimmed[0..2].parse::<u32>().map_err(|_| {
        AppError::Validation("Jam kirim WIB harus berupa angka (00-23).".into())
    })?;
    let mm = trimmed[3..5].parse::<u32>().map_err(|_| {
        AppError::Validation("Menit kirim WIB harus berupa angka (00-59).".into())
    })?;
    if !trimmed[0..2].bytes().all(|b| b.is_ascii_digit())
        || !trimmed[3..5].bytes().all(|b| b.is_ascii_digit())
        || hh > 23
        || mm > 59
    {
        return Err(AppError::Validation(
            "Jam kirim WIB harus antara 00:00 sampai 23:59.".into(),
        ));
    }
    Ok(format!("{hh:02}:{mm:02}"))
}

pub fn parse_and_validate_recipients(
    raw: &[String],
    require_non_empty: bool,
) -> AppResult<Vec<String>> {
    if raw.len() > 50 {
        return Err(AppError::Validation(format!(
            "Jumlah entri penerima terlalu banyak (maksimal {MAX_RECIPIENTS} alamat email)."
        )));
    }
    let mut out = Vec::new();
    let mut seen = HashSet::new();

    for entry in raw {
        let trimmed = entry.trim().to_ascii_lowercase();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.len() > 254 {
            return Err(AppError::Validation(
                "Alamat email penerima maksimal 254 karakter.".into(),
            ));
        }
        if !trimmed.is_ascii()
            || trimmed.chars().any(|c| {
                c.is_ascii_control()
                    || c.is_ascii_whitespace()
                    || matches!(c, ',' | ';' | '<' | '>')
            })
        {
            return Err(AppError::Validation(format!(
                "Alamat email tidak valid: {trimmed}"
            )));
        }
        let Some((local, domain)) = trimmed.split_once('@') else {
            return Err(AppError::Validation(format!(
                "Alamat email tidak valid: {trimmed}"
            )));
        };
        if local.is_empty()
            || !domain.contains('.')
            || domain.starts_with('.')
            || domain.ends_with('.')
            || domain.contains("..")
            || Address::from_str(&trimmed).is_err()
        {
            return Err(AppError::Validation(format!(
                "Alamat email tidak valid: {trimmed}"
            )));
        }
        if seen.insert(trimmed.clone()) {
            out.push(trimmed);
            if out.len() > MAX_RECIPIENTS {
                return Err(AppError::Validation(format!(
                    "Maksimal {MAX_RECIPIENTS} alamat email penerima."
                )));
            }
        }
    }

    if require_non_empty && out.is_empty() {
        return Err(AppError::Validation(
            "Minimal 1 alamat email penerima harus diisi saat laporan otomatis diaktifkan."
                .into(),
        ));
    }

    Ok(out)
}

pub fn decode_recipients_json(raw: &str) -> Vec<String> {
    serde_json::from_str::<Vec<String>>(raw).unwrap_or_default()
}

pub fn compute_min_schedule_date_on_save(
    prev_enabled: bool,
    prev_time: &str,
    prev_min_date: Option<&str>,
    new_enabled: bool,
    new_time: &str,
    now: DateTime<FixedOffset>,
) -> Option<String> {
    if !new_enabled {
        return None;
    }
    let now = now.with_timezone(&wib_offset());
    if !prev_enabled || prev_time != new_time {
        let today_naive = now.date_naive();
        let hhmm = now.format("%H:%M").to_string();
        let target_date = if hhmm.as_str() >= new_time {
            today_naive + chrono::Duration::days(1)
        } else {
            today_naive
        };
        return Some(target_date.format("%Y-%m-%d").to_string());
    }
    prev_min_date
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

pub fn compute_next_scheduled_run_wib(
    enabled: bool,
    send_time_wib: &str,
    recipients: &[String],
    min_schedule_date: Option<&str>,
    today_scheduled: Option<&EmailReportLogRow>,
    now: DateTime<FixedOffset>,
) -> Option<String> {
    if !enabled || recipients.is_empty() {
        return None;
    }
    let now = now.with_timezone(&wib_offset());
    let today_naive = now.date_naive();
    let today_str = today_naive.format("%Y-%m-%d").to_string();
    let tomorrow_str = (today_naive + chrono::Duration::days(1))
        .format("%Y-%m-%d")
        .to_string();

    if let Some(log) = today_scheduled {
        if log.status == "FAILED" && log.attempt_count < MAX_SCHEDULED_ATTEMPTS {
            if let Some(ref retry_at) = log.next_retry_at {
                if let Ok(dt) = DateTime::parse_from_rfc3339(retry_at) {
                    return Some(format!(
                        "Ulangi {}",
                        format_wib_timestamp(dt.with_timezone(&wib_offset()))
                    ));
                }
            }
        }
    }

    let min_date = min_schedule_date
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&today_str);

    let today_done = matches!(
        today_scheduled,
        Some(log) if log.status == "SENT" || (log.status == "FAILED" && log.next_retry_at.is_none())
    );

    let target_date = if min_date > today_str.as_str() {
        min_date.to_string()
    } else if today_done {
        tomorrow_str
    } else {
        today_str
    };

    Some(format!("{} {} WIB", format_date_dmy(&target_date), send_time_wib))
}

#[derive(Debug, Clone, FromRow)]
pub struct EmailReportSettingsRow {
    pub id: i64,
    pub enabled: i64,
    pub send_time_wib: String,
    pub recipients_json: String,
    pub min_schedule_date: Option<String>,
    pub updated_at: String,
    pub updated_by_username: String,
}

#[derive(Debug, Clone, FromRow)]
pub struct EmailReportLogRow {
    pub id: i64,
    pub business_date: String,
    pub trigger_type: String,
    pub status: String,
    pub is_zero_activity: i64,
    pub recipients_json: String,
    pub recipient_count: i64,
    pub subject: String,
    pub pdf_bytes: i64,
    pub attempt_count: i64,
    pub next_retry_at: Option<String>,
    pub error_message: String,
    pub triggered_by_user_id: Option<i64>,
    pub triggered_by_username: String,
    pub started_at: String,
    pub completed_at: Option<String>,
}

impl From<EmailReportLogRow> for EmailReportLogItem {
    fn from(r: EmailReportLogRow) -> Self {
        Self {
            id: r.id,
            business_date: r.business_date,
            trigger_type: r.trigger_type,
            status: r.status,
            is_zero_activity: r.is_zero_activity != 0,
            recipients: decode_recipients_json(&r.recipients_json),
            recipient_count: r.recipient_count,
            subject: r.subject,
            pdf_bytes: r.pdf_bytes,
            attempt_count: r.attempt_count,
            next_retry_at: r.next_retry_at,
            error_message: r.error_message,
            triggered_by_username: r.triggered_by_username,
            started_at: r.started_at,
            completed_at: r.completed_at,
        }
    }
}

pub async fn load_email_settings_row(pool: &SqlitePool) -> Result<EmailReportSettingsRow, sqlx::Error> {
    let existing: Option<EmailReportSettingsRow> =
        sqlx::query_as("SELECT * FROM email_report_settings WHERE id = 1")
            .fetch_optional(pool)
            .await?;
    Ok(existing.unwrap_or_else(|| EmailReportSettingsRow {
        id: 1,
        enabled: 0,
        send_time_wib: "23:30".to_string(),
        recipients_json: "[]".to_string(),
        min_schedule_date: None,
        updated_at: rfc3339_wib(now_wib()),
        updated_by_username: "system".to_string(),
    }))
}

pub async fn collect_daily_email_bundle(
    pool: &SqlitePool,
    business_date: &str,
    generated_at: DateTime<FixedOffset>,
) -> AppResult<DailyEmailReportBundle> {
    let target_date = NaiveDate::parse_from_str(business_date, "%Y-%m-%d")
        .map_err(|_| AppError::Validation("Format tanggal tidak valid (harus YYYY-MM-DD)".into()))?;
    let yesterday_date = (target_date - chrono::Duration::days(1))
        .format("%Y-%m-%d")
        .to_string();
    let prev7_start = (target_date - chrono::Duration::days(7))
        .format("%Y-%m-%d")
        .to_string();
    let prev7_end = yesterday_date.clone();

    // Single read-only WAL transaction for consistent snapshot across all sections
    let mut tx = pool.begin().await?;

    let report = build_daily_report_in_tx(&mut tx, business_date).await?;

    let has_stock_snapshots: (i64,) = sqlx::query_as(
        "SELECT EXISTS(SELECT 1 FROM daily_stock_item_snapshots WHERE business_date = ?)",
    )
    .bind(business_date)
    .fetch_one(&mut *tx)
    .await?;

    let has_stock_movements: (i64,) = sqlx::query_as(
        "SELECT EXISTS(SELECT 1 FROM stock_item_movements WHERE business_date = ?)",
    )
    .bind(business_date)
    .fetch_one(&mut *tx)
    .await?;

    let receipt_header: Option<(String,)> =
        sqlx::query_as("SELECT header_text FROM receipt_settings WHERE id = 1")
            .fetch_optional(&mut *tx)
            .await?;
    let store_name = receipt_header
        .and_then(|(txt,)| {
            txt.lines()
                .map(str::trim)
                .find(|l| !l.is_empty())
                .map(str::to_string)
        })
        .unwrap_or_else(|| "Nasi Uduk 22 Kosambi".to_string());

    let (yesterday_paid_count, yesterday_paid_total): (i64, i64) = sqlx::query_as(
        "SELECT COUNT(*), COALESCE(SUM(total_amount), 0) FROM orders WHERE business_date = ? AND status = 'PAID'",
    )
    .bind(&yesterday_date)
    .fetch_one(&mut *tx)
    .await?;

    let prev7_rows: Vec<(String, i64)> = sqlx::query_as(
        r#"
        SELECT days.d, COALESCE(SUM(o.total_amount), 0) AS day_paid
        FROM (
            SELECT business_date AS d FROM store_days WHERE business_date BETWEEN ? AND ?
            UNION
            SELECT DISTINCT business_date AS d FROM orders WHERE business_date BETWEEN ? AND ? AND status = 'PAID'
        ) days
        LEFT JOIN orders o ON o.business_date = days.d AND o.status = 'PAID'
        GROUP BY days.d
        "#,
    )
    .bind(&prev7_start)
    .bind(&prev7_end)
    .bind(&prev7_start)
    .bind(&prev7_end)
    .fetch_all(&mut *tx)
    .await?;

    let prev7_active_days = prev7_rows.len() as i64;
    let prev7_sum: i128 = prev7_rows.iter().map(|(_, amt)| *amt as i128).sum();
    let prev7_avg_paid_total = if prev7_active_days > 0 {
        (prev7_sum / prev7_active_days as i128) as i64
    } else {
        0
    };

    let paid_order_times: Vec<(String, i64)> = sqlx::query_as(
        "SELECT created_at, total_amount FROM orders WHERE business_date = ? AND status = 'PAID'",
    )
    .bind(business_date)
    .fetch_all(&mut *tx)
    .await?;

    tx.commit().await?;

    let wib = wib_offset();
    let mut hour_buckets: HashMap<u32, (i64, i64)> = HashMap::new();
    for (created_at, total_amount) in paid_order_times {
        if let Ok(dt) = DateTime::parse_from_rfc3339(&created_at) {
            let hr = dt.with_timezone(&wib).hour();
            let entry = hour_buckets.entry(hr).or_insert((0, 0));
            entry.0 += 1;
            entry.1 += total_amount;
        }
    }
    let mut peak_hours: Vec<PeakHourStatPdf> = hour_buckets
        .into_iter()
        .map(|(hour, (order_count, paid_total))| PeakHourStatPdf {
            hour,
            order_count,
            paid_total,
        })
        .collect();
    peak_hours.sort_by(|a, b| {
        b.order_count
            .cmp(&a.order_count)
            .then(b.paid_total.cmp(&a.paid_total))
            .then(a.hour.cmp(&b.hour))
    });

    let has_snaps = has_stock_snapshots.0 != 0;
    let has_moves = has_stock_movements.0 != 0;
    let is_zero_activity = report.store_status == "NOT_OPENED"
        && report.revenue.paid_count == 0
        && report.revenue.unpaid_count == 0
        && report.revenue.voided_count == 0
        && report.expenses.is_empty()
        && !has_moves;

    Ok(DailyEmailReportBundle {
        store_name,
        generated_at_wib: format_wib_timestamp(generated_at),
        report,
        has_stock_snapshots: has_snaps,
        has_stock_movements: has_moves,
        is_zero_activity,
        yesterday_date,
        yesterday_paid_total,
        yesterday_paid_count,
        prev7_active_days,
        prev7_avg_paid_total,
        peak_hours,
    })
}

fn compose_daily_email_payload(bundle: &DailyEmailReportBundle) -> AppResult<OutgoingEmail> {
    let rep = &bundle.report;
    let rev = &rep.revenue;
    let date_dmy = format_date_dmy(&rep.business_date);

    if bundle.is_zero_activity {
        let subject = format!("[NotaDigital] Laporan Harian {date_dmy} - Tidak Ada Aktivitas");
        let body_text = format!(
            "Halo,\n\n\
            Tidak ada aktivitas/transaksi hari ini ({date_dmy}).\n\
            - Status Toko: Belum Dibuka / Libur\n\
            - Nota Lunas: 0\n\
            - Pengeluaran: Rp 0\n\n\
            Jadwal pengiriman otomatis berjalan normal.\n\
            Dikirim pada: {}\n\
            -- {}\n",
            bundle.generated_at_wib, bundle.store_name
        );
        return Ok(OutgoingEmail {
            to: Vec::new(),
            subject,
            body_text,
            attachment: None,
        });
    }

    let pdf_bytes = generate_daily_report_pdf(bundle)?;
    let filename = format!("laporan-harian-{}.pdf", rep.business_date);
    let subject = format!(
        "[NotaDigital] Laporan & Analisa Harian {date_dmy} | Omzet {}",
        format_idr(rev.paid_total)
    );

    let mut body = format!(
        "Halo,\n\n\
        Berikut ringkasan laporan harian {} untuk tanggal {date_dmy}:\n\
        - Omzet Lunas (PAID): {} ({} nota, {} porsi)\n\
        - Tunai: {} ({} nota) | QRIS: {} ({} nota) | Platform/Lainnya: {} ({} nota)\n\
        - Untung Penjualan (Omzet - Modal Menu): {} (Modal Menu: {})\n\
        - Arus Kas Bersih (Omzet - Pengeluaran): {} (Pengeluaran: {})\n\
        - Total Diskon: {} ({} nota)\n",
        bundle.store_name,
        format_idr(rev.paid_total),
        rev.paid_count,
        rev.total_portions_sold,
        format_idr(rev.cash_total),
        rev.cash_count,
        format_idr(rev.qris_total),
        rev.qris_count,
        format_idr(rev.other_paid_total),
        rev.other_paid_count,
        format_idr(rev.sales_profit),
        format_idr(rev.total_cost),
        format_idr(rev.net_profit),
        format_idr(rev.total_expenses),
        format_idr(rev.total_discounts),
        rev.discounted_orders,
    );

    if rev.unset_cost_qty > 0 {
        body.push_str(&format!(
            "\nPerhatian: {} porsi ({} menu) belum memiliki harga modal sehingga Untung Penjualan masih perkiraan sementara.\n",
            rev.unset_cost_qty, rev.unset_cost_menu_count
        ));
    }
    if rev.unpaid_count > 0 {
        body.push_str(&format!(
            "Perhatian: Terdapat {} nota Belum Bayar senilai {}.\n",
            rev.unpaid_count,
            format_idr(rev.unpaid_total)
        ));
    }

    body.push_str(&format!(
        "\nAnalisa lengkap serta rincian channel, menu, promo/voucher, pengeluaran, dan stok terlampir pada file PDF ({filename}).\n\
        Dikirim pada: {}\n",
        bundle.generated_at_wib
    ));

    Ok(OutgoingEmail {
        to: Vec::new(),
        subject,
        body_text: body,
        attachment: Some((filename, pdf_bytes)),
    })
}

struct EmailLogOutcome<'a> {
    status: &'a str,
    is_zero_activity: bool,
    subject: &'a str,
    pdf_bytes: i64,
    next_retry_at: Option<String>,
    error_message: &'a str,
    completed_at: &'a str,
}

async fn finalize_email_log(
    pool: &SqlitePool,
    log_id: i64,
    outcome: &EmailLogOutcome<'_>,
) -> Result<(), sqlx::Error> {
    let mut tx = begin_write_tx(pool).await?;
    sqlx::query(
        r#"
        UPDATE email_report_logs
        SET status = ?,
            is_zero_activity = ?,
            subject = ?,
            pdf_bytes = ?,
            next_retry_at = ?,
            error_message = ?,
            completed_at = ?
        WHERE id = ?
        "#,
    )
    .bind(outcome.status)
    .bind(if outcome.is_zero_activity { 1_i64 } else { 0_i64 })
    .bind(outcome.subject)
    .bind(outcome.pdf_bytes)
    .bind(outcome.next_retry_at.as_deref())
    .bind(outcome.error_message)
    .bind(outcome.completed_at)
    .bind(log_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

async fn finalize_email_log_resilient(
    pool: &SqlitePool,
    log_id: i64,
    outcome: &EmailLogOutcome<'_>,
) {
    for attempt in 0..3 {
        match finalize_email_log(pool, log_id, outcome).await {
            Ok(()) => return,
            Err(err) => {
                if attempt == 2 {
                    tracing::error!(
                        log_id,
                        status = outcome.status,
                        error = %err,
                        "gagal memperbarui status log email di database setelah 3 percobaan"
                    );
                } else {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
        }
    }
}

pub async fn sweep_stale_pending_logs(
    pool: &SqlitePool,
    now: DateTime<FixedOffset>,
) -> Result<usize, sqlx::Error> {
    let now_w = now.with_timezone(&wib_offset());
    let pending: Vec<(i64, String)> =
        sqlx::query_as("SELECT id, started_at FROM email_report_logs WHERE status = 'PENDING'")
            .fetch_all(pool)
            .await?;

    let stale_ids: Vec<i64> = pending
        .into_iter()
        .filter_map(|(id, started_at)| {
            let is_stale = match DateTime::parse_from_rfc3339(&started_at) {
                Ok(dt) => (now_w - dt.with_timezone(&wib_offset())).num_seconds() >= STALE_PENDING_SECONDS,
                Err(_) => true,
            };
            is_stale.then_some(id)
        })
        .collect();

    if stale_ids.is_empty() {
        return Ok(0);
    }

    let now_rfc3339 = rfc3339_wib(now_w);
    let mut updated_count = 0usize;
    let mut tx = begin_write_tx(pool).await?;
    for id in stale_ids {
        let res = sqlx::query(
            r#"
            UPDATE email_report_logs
            SET status = 'FAILED',
                next_retry_at = NULL,
                error_message = 'Proses server terhenti atau koneksi terputus saat pengiriman; kirim ulang secara manual jika belum diterima.',
                completed_at = ?
            WHERE id = ? AND status = 'PENDING'
            "#,
        )
        .bind(&now_rfc3339)
        .bind(id)
        .execute(&mut *tx)
        .await?;
        if res.rows_affected() > 0 {
            updated_count += 1;
        }
    }
    tx.commit().await?;
    if updated_count > 0 {
        tracing::warn!(updated_count, "swept stale PENDING email_report_logs rows to FAILED");
    }
    Ok(updated_count)
}

async fn fetch_log_item_by_id(pool: &SqlitePool, id: i64) -> AppResult<EmailReportLogItem> {
    let row: EmailReportLogRow = sqlx::query_as("SELECT * FROM email_report_logs WHERE id = ?")
        .bind(id)
        .fetch_one(pool)
        .await?;
    Ok(row.into())
}

fn require_configured_smtp(state: &AppState) -> AppResult<SmtpConfig> {
    match &state.smtp_state {
        SmtpConfigState::Configured(cfg) => Ok(cfg.clone()),
        SmtpConfigState::Unconfigured => Err(AppError::Conflict(
            "Konfigurasi SMTP belum diatur pada file .env server.".into(),
        )),
        SmtpConfigState::Invalid(reason) => Err(AppError::Conflict(reason.clone())),
    }
}

pub async fn send_test_email(state: &AppState, actor: &AuthUser) -> AppResult<EmailReportLogItem> {
    let _permit = state.email_semaphore.clone().try_acquire_owned().map_err(|_| {
        AppError::TooManyRequests("Pengiriman email lain sedang diproses. Coba beberapa saat lagi.".into())
    })?;
    let smtp = require_configured_smtp(state)?;
    let now = now_wib();
    let now_rfc3339 = rfc3339_wib(now);
    let business_date = now.format("%Y-%m-%d").to_string();
    let cooldown_cutoff = rfc3339_wib(now - chrono::Duration::seconds(MANUAL_TEST_COOLDOWN_SECONDS));
    let hour_cutoff = rfc3339_wib(now - chrono::Duration::hours(1));

    let mut tx = begin_write_tx(&state.pool).await?;
    let settings_opt: Option<EmailReportSettingsRow> =
        sqlx::query_as("SELECT * FROM email_report_settings WHERE id = 1")
            .fetch_optional(&mut *tx)
            .await?;
    let recipients = settings_opt
        .map(|s| decode_recipients_json(&s.recipients_json))
        .unwrap_or_default();
    if recipients.is_empty() {
        return Err(AppError::Validation(
            "Simpan minimal 1 alamat email penerima sebelum mengirim tes.".into(),
        ));
    }

    let recent_test: Option<(i64,)> = sqlx::query_as(
        "SELECT id FROM email_report_logs WHERE trigger_type = 'TEST' AND started_at > ? LIMIT 1",
    )
    .bind(&cooldown_cutoff)
    .fetch_optional(&mut *tx)
    .await?;
    if recent_test.is_some() {
        return Err(AppError::TooManyRequests(
            "Tunggu minimal 30 detik sebelum mengirim email tes lagi.".into(),
        ));
    }

    let hourly_count: (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM email_report_logs WHERE trigger_type = 'TEST' AND started_at >= ?",
    )
    .bind(&hour_cutoff)
    .fetch_one(&mut *tx)
    .await?;
    if hourly_count.0 >= MAX_TEST_PER_HOUR {
        return Err(AppError::TooManyRequests(
            "Batas maksimal pengiriman email tes (10 kali per jam) tercapai.".into(),
        ));
    }

    let subject = format!("[NotaDigital] Tes Pengiriman Email ({})", format_wib_timestamp(now));
    let recipients_json = serde_json::to_string(&recipients).unwrap_or_else(|_| "[]".to_string());
    let res = sqlx::query(
        r#"
        INSERT INTO email_report_logs (
            business_date, trigger_type, status, is_zero_activity, recipients_json, recipient_count,
            subject, pdf_bytes, attempt_count, next_retry_at, error_message,
            triggered_by_user_id, triggered_by_username, started_at, completed_at
        )
        VALUES (?, 'TEST', 'PENDING', 0, ?, ?, ?, 0, 1, NULL, '', ?, ?, ?, NULL)
        "#,
    )
    .bind(&business_date)
    .bind(&recipients_json)
    .bind(recipients.len() as i64)
    .bind(&subject)
    .bind(actor.id)
    .bind(&actor.username)
    .bind(&now_rfc3339)
    .execute(&mut *tx)
    .await?;
    let log_id = res.last_insert_rowid();
    tx.commit().await?;

    let outgoing = OutgoingEmail {
        to: recipients.clone(),
        subject: subject.clone(),
        body_text: format!(
            "Halo,\n\nIni adalah email tes dari NotaDigital untuk memastikan konfigurasi SMTP server dan daftar penerima berfungsi normal.\n\nDikirim oleh: @{}\nWaktu (WIB): {}\n",
            actor.username,
            format_wib_timestamp(now)
        ),
        attachment: None,
    };

    let send_res = state.email_sender.send(&smtp, outgoing).await;
    let done_at = rfc3339_wib(now_wib());
    match send_res {
        Ok(()) => {
            finalize_email_log_resilient(
                &state.pool,
                log_id,
                &EmailLogOutcome {
                    status: "SENT",
                    is_zero_activity: false,
                    subject: &subject,
                    pdf_bytes: 0,
                    next_retry_at: None,
                    error_message: "",
                    completed_at: &done_at,
                },
            )
            .await;
            tracing::info!(
                actor = %actor.username,
                recipients = recipients.len(),
                "test email sent"
            );
            fetch_log_item_by_id(&state.pool, log_id).await
        }
        Err(err) => {
            finalize_email_log_resilient(
                &state.pool,
                log_id,
                &EmailLogOutcome {
                    status: "FAILED",
                    is_zero_activity: false,
                    subject: &subject,
                    pdf_bytes: 0,
                    next_retry_at: None,
                    error_message: &err.message,
                    completed_at: &done_at,
                },
            )
            .await;
            Err(AppError::BadGateway(err.message))
        }
    }
}

pub async fn send_manual_daily_report(
    state: &AppState,
    actor: &AuthUser,
    business_date: &str,
) -> AppResult<EmailReportLogItem> {
    let _permit = state.email_semaphore.clone().try_acquire_owned().map_err(|_| {
        AppError::TooManyRequests("Pengiriman email lain sedang diproses. Coba beberapa saat lagi.".into())
    })?;
    let smtp = require_configured_smtp(state)?;
    let now = now_wib();
    let today = now.format("%Y-%m-%d").to_string();
    if business_date > today.as_str() {
        return Err(AppError::Validation(
            "Tanggal laporan tidak boleh melebihi hari ini (WIB).".into(),
        ));
    }

    let now_rfc3339 = rfc3339_wib(now);
    let cooldown_cutoff = rfc3339_wib(now - chrono::Duration::seconds(MANUAL_TEST_COOLDOWN_SECONDS));
    let day_start = now
        .date_naive()
        .and_hms_opt(0, 0, 0)
        .and_then(|ndt| ndt.and_local_timezone(wib_offset()).single())
        .map(rfc3339_wib)
        .unwrap_or_else(|| now_rfc3339.clone());

    let mut tx = begin_write_tx(&state.pool).await?;
    let settings_opt: Option<EmailReportSettingsRow> =
        sqlx::query_as("SELECT * FROM email_report_settings WHERE id = 1")
            .fetch_optional(&mut *tx)
            .await?;
    let recipients = settings_opt
        .map(|s| decode_recipients_json(&s.recipients_json))
        .unwrap_or_default();
    if recipients.is_empty() {
        return Err(AppError::Validation(
            "Belum ada email penerima. Minta Admin mengatur penerima di menu Admin -> Laporan Email."
                .into(),
        ));
    }

    let recent_manual: Option<(i64,)> = sqlx::query_as(
        "SELECT id FROM email_report_logs WHERE trigger_type = 'MANUAL' AND started_at > ? LIMIT 1",
    )
    .bind(&cooldown_cutoff)
    .fetch_optional(&mut *tx)
    .await?;
    if recent_manual.is_some() {
        return Err(AppError::TooManyRequests(
            "Tunggu minimal 30 detik sebelum mengirim laporan manual lagi.".into(),
        ));
    }

    let daily_count: (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM email_report_logs WHERE trigger_type = 'MANUAL' AND started_at >= ?",
    )
    .bind(&day_start)
    .fetch_one(&mut *tx)
    .await?;
    if daily_count.0 >= MAX_MANUAL_PER_DAY {
        return Err(AppError::TooManyRequests(
            "Batas maksimal kirim laporan manual hari ini (20 kali) tercapai.".into(),
        ));
    }

    let recipients_json = serde_json::to_string(&recipients).unwrap_or_else(|_| "[]".to_string());
    let init_subject = format!("[NotaDigital] Laporan Harian {}", format_date_dmy(business_date));
    let res = sqlx::query(
        r#"
        INSERT INTO email_report_logs (
            business_date, trigger_type, status, is_zero_activity, recipients_json, recipient_count,
            subject, pdf_bytes, attempt_count, next_retry_at, error_message,
            triggered_by_user_id, triggered_by_username, started_at, completed_at
        )
        VALUES (?, 'MANUAL', 'PENDING', 0, ?, ?, ?, 0, 1, NULL, '', ?, ?, ?, NULL)
        "#,
    )
    .bind(business_date)
    .bind(&recipients_json)
    .bind(recipients.len() as i64)
    .bind(&init_subject)
    .bind(actor.id)
    .bind(&actor.username)
    .bind(&now_rfc3339)
    .execute(&mut *tx)
    .await?;
    let log_id = res.last_insert_rowid();
    tx.commit().await?;

    let outcome = build_and_send_bundle(state, &smtp, business_date, &recipients, now).await;
    let done_at = rfc3339_wib(now_wib());
    match outcome {
        Ok((is_zero, subject, pdf_bytes)) => {
            finalize_email_log_resilient(
                &state.pool,
                log_id,
                &EmailLogOutcome {
                    status: "SENT",
                    is_zero_activity: is_zero,
                    subject: &subject,
                    pdf_bytes,
                    next_retry_at: None,
                    error_message: "",
                    completed_at: &done_at,
                },
            )
            .await;
            tracing::info!(
                actor = %actor.username,
                business_date,
                is_zero,
                pdf_bytes,
                recipients = recipients.len(),
                "manual daily email report sent"
            );
            fetch_log_item_by_id(&state.pool, log_id).await
        }
        Err((is_zero, subject, err)) => {
            finalize_email_log_resilient(
                &state.pool,
                log_id,
                &EmailLogOutcome {
                    status: "FAILED",
                    is_zero_activity: is_zero,
                    subject: &subject,
                    pdf_bytes: 0,
                    next_retry_at: None,
                    error_message: &err.message,
                    completed_at: &done_at,
                },
            )
            .await;
            Err(AppError::BadGateway(err.message))
        }
    }
}

fn redact_internal_bundle_error(err: AppError) -> EmailSendError {
    let message = match err {
        AppError::Database(db_err) => {
            tracing::error!(error = %db_err, "gagal membaca database saat menyusun laporan email");
            "Gagal membaca data laporan dari database.".to_string()
        }
        AppError::Internal(internal) => {
            tracing::error!(error = %internal, "kesalahan internal saat membuat PDF laporan");
            "Terjadi kesalahan internal saat membuat PDF laporan.".to_string()
        }
        other => sanitize_error_text(&other.to_string()),
    };
    EmailSendError {
        retryable: false,
        message,
    }
}

async fn build_and_send_bundle(
    state: &AppState,
    smtp: &SmtpConfig,
    business_date: &str,
    recipients: &[String],
    now: DateTime<FixedOffset>,
) -> Result<(bool, String, i64), (bool, String, EmailSendError)> {
    let fallback_subject = format!("[NotaDigital] Laporan Harian {}", format_date_dmy(business_date));
    let bundle = collect_daily_email_bundle(&state.pool, business_date, now)
        .await
        .map_err(|e| (false, fallback_subject.clone(), redact_internal_bundle_error(e)))?;
    let is_zero = bundle.is_zero_activity;
    let mut email = tokio::task::spawn_blocking(move || compose_daily_email_payload(&bundle))
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "blocking PDF join failure");
            (
                is_zero,
                fallback_subject.clone(),
                EmailSendError {
                    retryable: false,
                    message: "Terjadi kesalahan internal saat merakit PDF laporan.".to_string(),
                },
            )
        })?
        .map_err(|e| (is_zero, fallback_subject.clone(), redact_internal_bundle_error(e)))?;

    email.to = recipients.to_vec();
    let subject = email.subject.clone();
    let pdf_bytes = email
        .attachment
        .as_ref()
        .map(|(_, bytes)| bytes.len() as i64)
        .unwrap_or(0);

    match state.email_sender.send(smtp, email).await {
        Ok(()) => Ok((is_zero, subject, pdf_bytes)),
        Err(err) => Err((is_zero, subject, err)),
    }
}

struct ClaimedScheduledRun {
    log_id: i64,
    business_date: String,
    attempt_count: i64,
    recipients: Vec<String>,
}

fn is_retry_due(row: &EmailReportLogRow, now: DateTime<FixedOffset>) -> bool {
    row.status == "FAILED"
        && row.attempt_count < MAX_SCHEDULED_ATTEMPTS
        && row
            .next_retry_at
            .as_deref()
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .is_some_and(|dt| now >= dt)
}

pub async fn run_scheduled_tick_at(
    state: &AppState,
    now: DateTime<FixedOffset>,
) -> AppResult<Option<EmailReportLogItem>> {
    let now = now.with_timezone(&wib_offset());

    // Sweep crashed/timed-out PENDING rows (MANUAL, TEST, or prior-day SCHEDULED) regardless of schedule state.
    if let Err(err) = sweep_stale_pending_logs(&state.pool, now).await {
        tracing::warn!(error = %err, "failed to sweep stale PENDING email_report_logs");
    }

    let Ok(_permit) = state.email_semaphore.clone().try_acquire_owned() else {
        return Ok(None);
    };

    let SmtpConfigState::Configured(smtp) = &state.smtp_state else {
        return Ok(None);
    };
    let smtp = smtp.clone();

    let today_naive = now.date_naive();
    let today = today_naive.format("%Y-%m-%d").to_string();
    let yesterday = (today_naive - chrono::Duration::days(1))
        .format("%Y-%m-%d")
        .to_string();
    let hhmm = now.format("%H:%M").to_string();

    // Fast read-only pre-check so idle 30s ticks never acquire a SQLite write lock.
    let pre_settings = load_email_settings_row(&state.pool).await?;
    if pre_settings.enabled == 0 {
        return Ok(None);
    }
    let pre_recipients = decode_recipients_json(&pre_settings.recipients_json);
    if pre_recipients.is_empty() {
        return Ok(None);
    }
    let min_date_opt = pre_settings
        .min_schedule_date
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let yest_allowed = min_date_opt
        .as_deref()
        .is_none_or(|min_d| yesterday.as_str() >= min_d);
    let yest_retry_due = if yest_allowed {
        sqlx::query_as::<_, EmailReportLogRow>(
            "SELECT * FROM email_report_logs WHERE business_date = ? AND trigger_type = 'SCHEDULED' LIMIT 1",
        )
        .bind(&yesterday)
        .fetch_optional(&state.pool)
        .await?
        .is_some_and(|r| is_retry_due(&r, now))
    } else {
        false
    };

    let today_due = if hhmm >= pre_settings.send_time_wib
        && min_date_opt
            .as_deref()
            .is_none_or(|min_d| today.as_str() >= min_d)
    {
        match sqlx::query_as::<_, EmailReportLogRow>(
            "SELECT * FROM email_report_logs WHERE business_date = ? AND trigger_type = 'SCHEDULED' LIMIT 1",
        )
        .bind(&today)
        .fetch_optional(&state.pool)
        .await?
        {
            None => true,
            Some(row) => is_retry_due(&row, now),
        }
    } else {
        false
    };

    if !yest_retry_due && !today_due {
        return Ok(None);
    }

    let now_rfc3339 = rfc3339_wib(now);
    let mut tx = begin_write_tx(&state.pool).await?;

    let settings = match sqlx::query_as::<_, EmailReportSettingsRow>(
        "SELECT * FROM email_report_settings WHERE id = 1",
    )
    .fetch_optional(&mut *tx)
    .await?
    {
        Some(s) => s,
        None => return Ok(None),
    };

    if settings.enabled == 0 {
        return Ok(None);
    }
    let recipients = decode_recipients_json(&settings.recipients_json);
    if recipients.is_empty() {
        return Ok(None);
    }
    let min_date_str = settings
        .min_schedule_date
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let recipients_json = serde_json::to_string(&recipients).unwrap_or_else(|_| "[]".to_string());

    // 1. Check cross-midnight retry for yesterday first (before today's send_time_wib gate)
    let mut claimed: Option<ClaimedScheduledRun> = None;
    if min_date_str.is_none_or(|min_d| yesterday.as_str() >= min_d) {
        if let Some(yest_row) = sqlx::query_as::<_, EmailReportLogRow>(
            "SELECT * FROM email_report_logs WHERE business_date = ? AND trigger_type = 'SCHEDULED' LIMIT 1",
        )
        .bind(&yesterday)
        .fetch_optional(&mut *tx)
        .await?
        {
            if is_retry_due(&yest_row, now) {
                let next_attempt = yest_row.attempt_count + 1;
                let updated = sqlx::query(
                    r#"
                    UPDATE email_report_logs
                    SET status = 'PENDING',
                        attempt_count = ?,
                        next_retry_at = NULL,
                        recipients_json = ?,
                        recipient_count = ?,
                        started_at = ?,
                        completed_at = NULL
                    WHERE id = ? AND status = 'FAILED'
                    "#,
                )
                .bind(next_attempt)
                .bind(&recipients_json)
                .bind(recipients.len() as i64)
                .bind(&now_rfc3339)
                .bind(yest_row.id)
                .execute(&mut *tx)
                .await?;
                if updated.rows_affected() > 0 {
                    claimed = Some(ClaimedScheduledRun {
                        log_id: yest_row.id,
                        business_date: yesterday.clone(),
                        attempt_count: next_attempt,
                        recipients: recipients.clone(),
                    });
                }
            }
        }
    }

    // 2. Otherwise check today's scheduled slot
    if claimed.is_none()
        && hhmm >= settings.send_time_wib
        && min_date_str.is_none_or(|min_d| today.as_str() >= min_d)
    {
        let existing: Option<EmailReportLogRow> = sqlx::query_as(
            "SELECT * FROM email_report_logs WHERE business_date = ? AND trigger_type = 'SCHEDULED' LIMIT 1",
        )
        .bind(&today)
        .fetch_optional(&mut *tx)
        .await?;

        claimed = match existing {
            None => {
                let init_subject =
                    format!("[NotaDigital] Laporan Harian {}", format_date_dmy(&today));
                let res = sqlx::query(
                    r#"
                    INSERT INTO email_report_logs (
                        business_date, trigger_type, status, is_zero_activity, recipients_json, recipient_count,
                        subject, pdf_bytes, attempt_count, next_retry_at, error_message,
                        triggered_by_user_id, triggered_by_username, started_at, completed_at
                    )
                    VALUES (?, 'SCHEDULED', 'PENDING', 0, ?, ?, ?, 0, 1, NULL, '', NULL, 'scheduler', ?, NULL)
                    "#,
                )
                .bind(&today)
                .bind(&recipients_json)
                .bind(recipients.len() as i64)
                .bind(&init_subject)
                .bind(&now_rfc3339)
                .execute(&mut *tx)
                .await?;
                Some(ClaimedScheduledRun {
                    log_id: res.last_insert_rowid(),
                    business_date: today.clone(),
                    attempt_count: 1,
                    recipients: recipients.clone(),
                })
            }
            Some(row) if is_retry_due(&row, now) => {
                let next_attempt = row.attempt_count + 1;
                let updated = sqlx::query(
                    r#"
                    UPDATE email_report_logs
                    SET status = 'PENDING',
                        attempt_count = ?,
                        next_retry_at = NULL,
                        recipients_json = ?,
                        recipient_count = ?,
                        started_at = ?,
                        completed_at = NULL
                    WHERE id = ? AND status = 'FAILED'
                    "#,
                )
                .bind(next_attempt)
                .bind(&recipients_json)
                .bind(recipients.len() as i64)
                .bind(&now_rfc3339)
                .bind(row.id)
                .execute(&mut *tx)
                .await?;
                if updated.rows_affected() > 0 {
                    Some(ClaimedScheduledRun {
                        log_id: row.id,
                        business_date: today.clone(),
                        attempt_count: next_attempt,
                        recipients: recipients.clone(),
                    })
                } else {
                    None
                }
            }
            Some(_) => None,
        };
    }

    tx.commit().await?;

    let Some(run) = claimed else {
        return Ok(None);
    };

    let outcome = build_and_send_bundle(state, &smtp, &run.business_date, &run.recipients, now).await;
    let done_rfc3339 = rfc3339_wib(now_wib());
    match outcome {
        Ok((is_zero, subject, pdf_bytes)) => {
            finalize_email_log_resilient(
                &state.pool,
                run.log_id,
                &EmailLogOutcome {
                    status: "SENT",
                    is_zero_activity: is_zero,
                    subject: &subject,
                    pdf_bytes,
                    next_retry_at: None,
                    error_message: "",
                    completed_at: &done_rfc3339,
                },
            )
            .await;
            tracing::info!(
                business_date = %run.business_date,
                is_zero,
                pdf_bytes,
                attempt = run.attempt_count,
                recipients = run.recipients.len(),
                "scheduled daily email report sent"
            );
        }
        Err((is_zero, subject, err)) => {
            let next_retry = if err.retryable && run.attempt_count < MAX_SCHEDULED_ATTEMPTS {
                let wait_mins = if run.attempt_count == 1 { 5 } else { 15 };
                Some(rfc3339_wib(now + chrono::Duration::minutes(wait_mins)))
            } else {
                None
            };
            finalize_email_log_resilient(
                &state.pool,
                run.log_id,
                &EmailLogOutcome {
                    status: "FAILED",
                    is_zero_activity: is_zero,
                    subject: &subject,
                    pdf_bytes: 0,
                    next_retry_at: next_retry.clone(),
                    error_message: &err.message,
                    completed_at: &done_rfc3339,
                },
            )
            .await;
            tracing::warn!(
                business_date = %run.business_date,
                attempt = run.attempt_count,
                retryable = err.retryable,
                next_retry = ?next_retry,
                error = %err.message,
                "scheduled daily email report failed"
            );
        }
    }

    Ok(Some(fetch_log_item_by_id(&state.pool, run.log_id).await?))
}

pub fn spawn_daily_email_scheduler(
    state: AppState,
    mut shutdown_rx: watch::Receiver<bool>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(30));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        // First tick runs immediately at startup to sweep any crashed PENDING rows or catch-up missed sends cleanly.
        loop {
            tokio::select! {
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        break;
                    }
                }
                _ = interval.tick() => {
                    if *shutdown_rx.borrow() {
                        break;
                    }
                    if let Err(err) = run_scheduled_tick_at(&state, now_wib()).await {
                        tracing::warn!(error = %err, "daily email scheduler tick failed");
                    }
                }
            }
        }
    })
}

pub async fn prune_old_email_report_logs(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    let cutoff = rfc3339_wib(now_wib() - chrono::Duration::days(180));
    sqlx::query("DELETE FROM email_report_logs WHERE started_at < ?")
        .bind(&cutoff)
        .execute(pool)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn validate_send_time_rejects_bad_formats() {
        assert_eq!(validate_send_time_wib("23:30").unwrap(), "23:30");
        assert_eq!(validate_send_time_wib(" 00:05 ").unwrap(), "00:05");
        assert!(validate_send_time_wib("24:00").is_err());
        assert!(validate_send_time_wib("23:60").is_err());
        assert!(validate_send_time_wib("9:30").is_err());
        assert!(validate_send_time_wib("aa:bb").is_err());
    }

    #[test]
    fn validate_recipients_prevents_injection_and_dedups() {
        let valid = parse_and_validate_recipients(
            &[
                " Owner@Warung.ID ".to_string(),
                "owner@warung.id".to_string(),
                "admin@warung.id".to_string(),
            ],
            true,
        )
        .unwrap();
        assert_eq!(valid, vec!["owner@warung.id", "admin@warung.id"]);

        assert!(parse_and_validate_recipients(&["bad\r\nBcc:x@y.com".into()], true).is_err());
        assert!(parse_and_validate_recipients(&["a@b.com,c@d.com".into()], true).is_err());
        assert!(parse_and_validate_recipients(&[], true).is_err());
        assert_eq!(parse_and_validate_recipients(&[], false).unwrap(), Vec::<String>::new());
    }

    #[test]
    fn min_schedule_date_skips_today_when_enabled_after_target_time() {
        let wib = wib_offset();
        let after = wib.with_ymd_and_hms(2026, 12, 2, 23, 45, 0).unwrap();
        assert_eq!(
            compute_min_schedule_date_on_save(false, "23:30", None, true, "23:30", after),
            Some("2026-12-03".to_string())
        );

        let before = wib.with_ymd_and_hms(2026, 12, 2, 21, 15, 0).unwrap();
        assert_eq!(
            compute_min_schedule_date_on_save(false, "23:30", None, true, "23:30", before),
            Some("2026-12-02".to_string())
        );

        // Changing recipients only preserves existing min_schedule_date
        assert_eq!(
            compute_min_schedule_date_on_save(
                true,
                "23:30",
                Some("2026-12-03"),
                true,
                "23:30",
                after
            ),
            Some("2026-12-03".to_string())
        );
    }

    #[test]
    fn compute_next_scheduled_run_covers_done_and_retry() {
        let wib = wib_offset();
        let now = wib.with_ymd_and_hms(2026, 12, 3, 21, 0, 0).unwrap();
        let rec = vec!["owner@warung.id".to_string()];

        assert_eq!(
            compute_next_scheduled_run_wib(true, "23:30", &rec, Some("2026-12-03"), None, now),
            Some("03-12-2026 23:30 WIB".to_string())
        );

        let sent_log = EmailReportLogRow {
            id: 1,
            business_date: "2026-12-03".into(),
            trigger_type: "SCHEDULED".into(),
            status: "SENT".into(),
            is_zero_activity: 0,
            recipients_json: "[]".into(),
            recipient_count: 1,
            subject: "".into(),
            pdf_bytes: 1000,
            attempt_count: 1,
            next_retry_at: None,
            error_message: "".into(),
            triggered_by_user_id: None,
            triggered_by_username: "scheduler".into(),
            started_at: "2026-12-03T23:30:00+07:00".into(),
            completed_at: Some("2026-12-03T23:30:02+07:00".into()),
        };
        assert_eq!(
            compute_next_scheduled_run_wib(true, "23:30", &rec, Some("2026-12-03"), Some(&sent_log), now),
            Some("04-12-2026 23:30 WIB".to_string())
        );
    }
}
