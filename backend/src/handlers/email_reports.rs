use axum::{
    extract::{Query, State},
    Json,
};
use serde::Deserialize;
use sqlx::{QueryBuilder, Sqlite};

use crate::{
    auth::{AuthUser, Role},
    db::{begin_write_tx, format_date_dmy, now_wib, parse_business_date, today_wib_date},
    email_report::{
        compute_min_schedule_date_on_save, compute_next_scheduled_run_wib, decode_recipients_json,
        load_email_settings_row, parse_and_validate_recipients, rfc3339_wib,
        send_manual_daily_report, send_test_email, validate_send_time_wib, EmailReportLogRow,
        EmailReportSettingsRow,
    },
    error::AppResult,
    models::{
        build_like_pattern, normalize_pagination, DailyEmailStatusResponse, EmailReportLogItem,
        EmailReportSettingsResponse, PaginatedResponse, SendDailyEmailRequest,
        SendDailyEmailResponse, UpdateEmailReportSettingsRequest,
    },
    AppState,
};

#[derive(Debug, Deserialize)]
pub struct EmailReportLogsQuery {
    pub status: Option<String>,
    pub trigger_type: Option<String>,
    pub q: Option<String>,
    pub page: Option<i64>,
    pub limit: Option<i64>,
}

async fn build_settings_response(
    state: &AppState,
    settings: EmailReportSettingsRow,
) -> AppResult<EmailReportSettingsResponse> {
    let now = now_wib();
    let today = now.format("%Y-%m-%d").to_string();
    let recipients = decode_recipients_json(&settings.recipients_json);

    let today_scheduled: Option<EmailReportLogRow> = sqlx::query_as(
        "SELECT * FROM email_report_logs WHERE business_date = ? AND trigger_type = 'SCHEDULED' LIMIT 1",
    )
    .bind(&today)
    .fetch_optional(&state.pool)
    .await?;

    let last_log: Option<EmailReportLogRow> =
        sqlx::query_as("SELECT * FROM email_report_logs ORDER BY id DESC LIMIT 1")
            .fetch_optional(&state.pool)
            .await?;

    let enabled = settings.enabled != 0;
    let next_scheduled_run_wib = compute_next_scheduled_run_wib(
        enabled,
        &settings.send_time_wib,
        &recipients,
        settings.min_schedule_date.as_deref(),
        today_scheduled.as_ref(),
        now,
    );

    Ok(EmailReportSettingsResponse {
        enabled,
        send_time_wib: settings.send_time_wib,
        recipients,
        min_schedule_date: settings.min_schedule_date,
        next_scheduled_run_wib,
        updated_at: settings.updated_at,
        updated_by_username: settings.updated_by_username,
        smtp: state.smtp_state.to_status_info(),
        last_log: last_log.map(EmailReportLogItem::from),
    })
}

pub async fn get_email_report_settings(
    auth: AuthUser,
    State(state): State<AppState>,
) -> AppResult<Json<EmailReportSettingsResponse>> {
    auth.require_roles(&[Role::Admin])?;
    let settings = load_email_settings_row(&state.pool).await?;
    Ok(Json(build_settings_response(&state, settings).await?))
}

pub async fn update_email_report_settings(
    auth: AuthUser,
    State(state): State<AppState>,
    Json(req): Json<UpdateEmailReportSettingsRequest>,
) -> AppResult<Json<EmailReportSettingsResponse>> {
    auth.require_roles(&[Role::Admin])?;

    let send_time_wib = validate_send_time_wib(&req.send_time_wib)?;
    let recipients = parse_and_validate_recipients(&req.recipients, req.enabled)?;
    let recipients_json = serde_json::to_string(&recipients).unwrap_or_else(|_| "[]".to_string());

    let now = now_wib();
    let now_rfc3339 = rfc3339_wib(now);
    let enabled_int: i64 = if req.enabled { 1 } else { 0 };

    let mut tx = begin_write_tx(&state.pool).await?;
    let current: Option<EmailReportSettingsRow> =
        sqlx::query_as("SELECT * FROM email_report_settings WHERE id = 1")
            .fetch_optional(&mut *tx)
            .await?;

    let (prev_enabled, prev_time, prev_min_date) = match current {
        Some(row) => (
            row.enabled != 0,
            row.send_time_wib,
            row.min_schedule_date,
        ),
        None => (false, "23:30".to_string(), None),
    };

    let min_schedule_date = compute_min_schedule_date_on_save(
        prev_enabled,
        &prev_time,
        prev_min_date.as_deref(),
        req.enabled,
        &send_time_wib,
        now,
    );

    sqlx::query(
        r#"
        INSERT INTO email_report_settings (
            id, enabled, send_time_wib, recipients_json, min_schedule_date, updated_at, updated_by_username
        )
        VALUES (1, ?, ?, ?, ?, ?, ?)
        ON CONFLICT(id) DO UPDATE SET
            enabled = excluded.enabled,
            send_time_wib = excluded.send_time_wib,
            recipients_json = excluded.recipients_json,
            min_schedule_date = excluded.min_schedule_date,
            updated_at = excluded.updated_at,
            updated_by_username = excluded.updated_by_username
        "#,
    )
    .bind(enabled_int)
    .bind(&send_time_wib)
    .bind(&recipients_json)
    .bind(&min_schedule_date)
    .bind(&now_rfc3339)
    .bind(&auth.username)
    .execute(&mut *tx)
    .await?;

    let updated: EmailReportSettingsRow =
        sqlx::query_as("SELECT * FROM email_report_settings WHERE id = 1")
            .fetch_one(&mut *tx)
            .await?;
    tx.commit().await?;

    tracing::info!(
        actor = %auth.username,
        enabled = req.enabled,
        send_time_wib = %send_time_wib,
        recipient_count = recipients.len(),
        min_schedule_date = ?min_schedule_date,
        "email report settings updated"
    );

    Ok(Json(build_settings_response(&state, updated).await?))
}

pub async fn send_test_email_handler(
    auth: AuthUser,
    State(state): State<AppState>,
) -> AppResult<Json<SendDailyEmailResponse>> {
    auth.require_roles(&[Role::Admin])?;
    let log = send_test_email(&state, &auth).await?;
    let message = format!("Email tes berhasil dikirim ke {} penerima.", log.recipient_count);
    Ok(Json(SendDailyEmailResponse { log, message }))
}

fn push_email_logs_filters<'a>(
    qb: &mut QueryBuilder<'a, Sqlite>,
    status: Option<&'a str>,
    trigger_type: Option<&'a str>,
    like: Option<&'a str>,
) {
    qb.push(" WHERE 1=1");
    if let Some(st) = status {
        qb.push(" AND status = ").push_bind(st);
    }
    if let Some(tt) = trigger_type {
        qb.push(" AND trigger_type = ").push_bind(tt);
    }
    if let Some(pat) = like {
        qb.push(" AND (LOWER(business_date) LIKE ")
            .push_bind(pat)
            .push(" ESCAPE '\\' OR LOWER(subject) LIKE ")
            .push_bind(pat)
            .push(" ESCAPE '\\' OR LOWER(recipients_json) LIKE ")
            .push_bind(pat)
            .push(" ESCAPE '\\' OR LOWER(error_message) LIKE ")
            .push_bind(pat)
            .push(" ESCAPE '\\')");
    }
}

pub async fn list_email_report_logs(
    auth: AuthUser,
    State(state): State<AppState>,
    Query(query): Query<EmailReportLogsQuery>,
) -> AppResult<Json<PaginatedResponse<EmailReportLogItem>>> {
    auth.require_roles(&[Role::Admin])?;
    let (page, limit, offset) = normalize_pagination(query.page, query.limit);
    let status_norm = query
        .status
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_uppercase);
    let trigger_norm = query
        .trigger_type
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_uppercase);
    let like = build_like_pattern(query.q.as_deref());

    let mut count_qb: QueryBuilder<'_, Sqlite> =
        QueryBuilder::new("SELECT COUNT(*) FROM email_report_logs");
    push_email_logs_filters(
        &mut count_qb,
        status_norm.as_deref(),
        trigger_norm.as_deref(),
        like.as_deref(),
    );
    let (total,): (i64,) = count_qb.build_query_as().fetch_one(&state.pool).await?;

    let mut rows_qb: QueryBuilder<'_, Sqlite> =
        QueryBuilder::new("SELECT * FROM email_report_logs");
    push_email_logs_filters(
        &mut rows_qb,
        status_norm.as_deref(),
        trigger_norm.as_deref(),
        like.as_deref(),
    );
    rows_qb
        .push(" ORDER BY started_at DESC, id DESC LIMIT ")
        .push_bind(limit)
        .push(" OFFSET ")
        .push_bind(offset);

    let rows: Vec<EmailReportLogRow> = rows_qb.build_query_as().fetch_all(&state.pool).await?;
    let items = rows.into_iter().map(EmailReportLogItem::from).collect();
    Ok(Json(PaginatedResponse::new(items, total, page, limit)))
}

pub async fn get_daily_email_status(
    auth: AuthUser,
    State(state): State<AppState>,
) -> AppResult<Json<DailyEmailStatusResponse>> {
    auth.require_roles(&[Role::Owner, Role::Admin])?;
    let settings = load_email_settings_row(&state.pool).await?;
    let recipients = decode_recipients_json(&settings.recipients_json);
    let recipient_count = recipients.len() as i64;
    let smtp_configured = state.smtp_state.is_configured();

    let last_sent: Option<(Option<String>,)> = sqlx::query_as(
        "SELECT completed_at FROM email_report_logs WHERE status = 'SENT' AND trigger_type IN ('SCHEDULED', 'MANUAL') ORDER BY id DESC LIMIT 1",
    )
    .fetch_optional(&state.pool)
    .await?;

    let reason = if !smtp_configured {
        Some(state.smtp_state.to_status_info().message)
    } else if recipient_count == 0 {
        Some("Belum ada email penerima. Minta Admin mengatur penerima di Admin -> Laporan Email.".into())
    } else {
        None
    };

    Ok(Json(DailyEmailStatusResponse {
        can_send: smtp_configured && recipient_count > 0,
        smtp_configured,
        recipient_count,
        enabled: settings.enabled != 0,
        send_time_wib: settings.send_time_wib,
        last_sent_at: last_sent.and_then(|(ts,)| ts),
        reason,
    }))
}

pub async fn send_daily_email_handler(
    auth: AuthUser,
    State(state): State<AppState>,
    payload: Option<axum::Json<SendDailyEmailRequest>>,
) -> AppResult<Json<SendDailyEmailResponse>> {
    auth.require_roles(&[Role::Owner, Role::Admin])?;
    let business_date = match payload
        .and_then(|Json(req)| req.business_date)
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
    {
        Some(raw) => parse_business_date(Some(&raw))?,
        None => today_wib_date(),
    };

    let mut log = send_manual_daily_report(&state, &auth, &business_date).await?;
    let date_dmy = format_date_dmy(&log.business_date);
    let message = if log.is_zero_activity {
        format!(
            "Email keterangan tanpa aktivitas ({date_dmy}) berhasil dikirim ke {} penerima.",
            log.recipient_count
        )
    } else {
        format!(
            "Laporan PDF harian ({date_dmy}) berhasil dikirim ke {} penerima.",
            log.recipient_count
        )
    };
    if auth.role != Role::Admin {
        log.recipients.clear();
    }
    Ok(Json(SendDailyEmailResponse { log, message }))
}
