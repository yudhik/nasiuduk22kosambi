use pdf_writer::{Content, Name, Pdf, Rect, Ref, Str};

use crate::{
    db::format_date_dmy,
    error::{AppError, AppResult},
    models::DailyReportResponse,
};

const PAGE_W: f32 = 595.28; // A4 width in pt
const PAGE_H: f32 = 841.89; // A4 height in pt
const MARGIN_X: f32 = 34.0;
const CONTENT_W: f32 = PAGE_W - 2.0 * MARGIN_X;
const TOP_Y: f32 = PAGE_H - 34.0;
const BOTTOM_Y: f32 = 42.0;

const MAX_PAGES: usize = 20;
const MAX_PDF_BYTES: usize = 2 * 1024 * 1024;
const CAP_CHANNELS: usize = 50;
const CAP_MENUS: usize = 200;
const CAP_DISCOUNTS: usize = 50;
const CAP_EXPENSES: usize = 200;
const CAP_STOCKS: usize = 200;

#[derive(Debug, Clone)]
pub struct PeakHourStatPdf {
    pub hour: u32,
    pub order_count: i64,
    pub paid_total: i64,
}

#[derive(Debug)]
pub struct DailyEmailReportBundle {
    pub store_name: String,
    pub generated_at_wib: String,
    pub report: DailyReportResponse,
    pub has_stock_snapshots: bool,
    pub has_stock_movements: bool,
    pub is_zero_activity: bool,
    pub yesterday_date: String,
    pub yesterday_paid_total: i64,
    pub yesterday_paid_count: i64,
    pub prev7_active_days: i64,
    pub prev7_avg_paid_total: i64,
    pub peak_hours: Vec<PeakHourStatPdf>,
}

// Standard 14 Helvetica Regular widths for ASCII 0x20..=0x7E (1/1000 em)
const HELV_REG_WIDTHS: [u16; 95] = [
    278, 278, 355, 556, 556, 889, 667, 191, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556, 556,
    556, 556, 556, 556, 556, 556, 556, 278, 278, 584, 584, 584, 556, 1015, 667, 667, 722, 722, 667,
    611, 778, 722, 278, 500, 667, 556, 833, 722, 778, 667, 778, 722, 667, 611, 722, 667, 944, 667,
    667, 611, 278, 278, 278, 469, 556, 333, 556, 556, 500, 556, 556, 278, 556, 556, 222, 222, 500,
    222, 833, 556, 556, 556, 556, 333, 500, 278, 556, 500, 722, 500, 500, 500, 334, 260, 334, 584,
];

// Standard 14 Helvetica-Bold widths for ASCII 0x20..=0x7E (1/1000 em)
const HELV_BOLD_WIDTHS: [u16; 95] = [
    278, 333, 474, 556, 556, 889, 722, 238, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556, 556,
    556, 556, 556, 556, 556, 556, 556, 333, 333, 584, 584, 584, 611, 975, 722, 722, 722, 722, 667,
    611, 778, 722, 278, 556, 722, 611, 833, 722, 778, 667, 778, 722, 667, 611, 722, 667, 944, 667,
    667, 611, 333, 278, 333, 584, 556, 333, 556, 611, 556, 611, 556, 333, 611, 611, 278, 278, 556,
    278, 889, 611, 611, 611, 611, 389, 556, 333, 611, 556, 778, 556, 556, 500, 389, 280, 389, 584,
];

#[derive(Clone, Copy)]
enum FontKind {
    Regular,
    Bold,
}

impl FontKind {
    fn pdf_name(self) -> Name<'static> {
        match self {
            FontKind::Regular => Name(b"F1"),
            FontKind::Bold => Name(b"F2"),
        }
    }
}

#[derive(Clone, Copy)]
enum Align {
    Left,
    Right,
}

#[derive(Clone, Copy)]
struct Rgb(f32, f32, f32);

const COL_BROWN_DARK: Rgb = Rgb(0.24, 0.12, 0.06);
const COL_BROWN: Rgb = Rgb(0.35, 0.19, 0.10);
const COL_MUTED: Rgb = Rgb(0.42, 0.36, 0.32);
const COL_CREAM: Rgb = Rgb(0.99, 0.96, 0.92);
const COL_ROW_ALT: Rgb = Rgb(0.98, 0.97, 0.95);
const COL_AMBER_BG: Rgb = Rgb(0.99, 0.95, 0.86);
const COL_AMBER_BORDER: Rgb = Rgb(0.86, 0.65, 0.32);
const COL_AMBER_HEADER: Rgb = Rgb(0.76, 0.42, 0.08);
const COL_BORDER: Rgb = Rgb(0.86, 0.82, 0.78);
const COL_GREEN: Rgb = Rgb(0.04, 0.46, 0.30);
const COL_GREEN_BG: Rgb = Rgb(0.93, 0.98, 0.95);
const COL_RED: Rgb = Rgb(0.75, 0.10, 0.22);
const COL_RED_BG: Rgb = Rgb(0.99, 0.93, 0.94);
const COL_WHITE: Rgb = Rgb(1.0, 1.0, 1.0);

#[derive(Clone, Copy)]
struct ColDef<'a> {
    label: &'a str,
    width: f32,
    align: Align,
}

pub fn sanitize_pdf_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '\r' | '\n' | '\t' => out.push(' '),
            '—' | '–' | '−' => out.push('-'),
            '‘' | '’' | '‚' => out.push('\''),
            '“' | '”' | '„' => out.push('"'),
            '•' | '·' => out.push('*'),
            '×' => out.push('x'),
            '÷' => out.push('/'),
            '≤' => out.push_str("<="),
            '≥' => out.push_str(">="),
            '≠' => out.push_str("!="),
            '…' => out.push_str("..."),
            c if c.is_ascii_control() => {}
            c if (c as u32) <= 0xFF => {
                let code = c as u32;
                if (0x20..=0x7E).contains(&code) || (0xA0..=0xFF).contains(&code) {
                    out.push(c);
                }
            }
            _ => out.push('?'),
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn to_winansi_bytes(text: &str) -> Vec<u8> {
    let sanitized = sanitize_pdf_text(text);
    sanitized
        .chars()
        .map(|c| {
            let u = c as u32;
            if (0x20..=0x7E).contains(&u) || (0xA0..=0xFF).contains(&u) {
                u as u8
            } else {
                b'?'
            }
        })
        .collect()
}

fn char_width_em(byte: u8, font: FontKind) -> u16 {
    if (0x20..=0x7E).contains(&byte) {
        let idx = (byte - 0x20) as usize;
        match font {
            FontKind::Regular => HELV_REG_WIDTHS[idx],
            FontKind::Bold => HELV_BOLD_WIDTHS[idx],
        }
    } else {
        556
    }
}

fn text_width(text: &str, font: FontKind, size: f32) -> f32 {
    let bytes = to_winansi_bytes(text);
    let total_em: u32 = bytes
        .iter()
        .map(|&b| u32::from(char_width_em(b, font)))
        .sum();
    (total_em as f32 / 1000.0) * size
}

fn truncate_to_width(text: &str, font: FontKind, size: f32, max_w: f32) -> String {
    let clean = sanitize_pdf_text(text);
    if text_width(&clean, font, size) <= max_w {
        return clean;
    }
    let ellipsis = "...";
    let ellipsis_w = text_width(ellipsis, font, size);
    if max_w <= ellipsis_w {
        return ellipsis.to_string();
    }
    let mut acc = String::new();
    for ch in clean.chars() {
        acc.push(ch);
        if text_width(&acc, font, size) + ellipsis_w > max_w {
            acc.pop();
            break;
        }
    }
    let trimmed = acc.trim_end();
    format!("{trimmed}{ellipsis}")
}

fn wrap_text(text: &str, font: FontKind, size: f32, max_w: f32) -> Vec<String> {
    let clean = sanitize_pdf_text(text);
    if clean.is_empty() {
        return vec![String::new()];
    }
    let mut lines = Vec::new();
    let mut current = String::new();

    for word in clean.split(' ') {
        let candidate = if current.is_empty() {
            word.to_string()
        } else {
            format!("{current} {word}")
        };
        if text_width(&candidate, font, size) <= max_w {
            current = candidate;
        } else {
            if !current.is_empty() {
                lines.push(current);
            }
            if text_width(word, font, size) <= max_w {
                current = word.to_string();
            } else {
                lines.push(truncate_to_width(word, font, size, max_w));
                current = String::new();
            }
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

pub fn format_thousands_u64(n: u64) -> String {
    let digits = n.to_string();
    let mut rev = String::with_capacity(digits.len() + digits.len() / 3);
    for (idx, ch) in digits.chars().rev().enumerate() {
        if idx > 0 && idx % 3 == 0 {
            rev.push('.');
        }
        rev.push(ch);
    }
    rev.chars().rev().collect()
}

pub fn format_thousands_id(n: i64) -> String {
    let formatted = format_thousands_u64(n.unsigned_abs());
    if n < 0 {
        format!("-{formatted}")
    } else {
        formatted
    }
}

pub fn format_idr(amount: i64) -> String {
    if amount < 0 {
        format!("-Rp {}", format_thousands_u64(amount.unsigned_abs()))
    } else {
        format!("Rp {}", format_thousands_u64(amount.unsigned_abs()))
    }
}

fn store_status_label(status: &str) -> &'static str {
    match status {
        "OPEN" => "Buka",
        "CLOSED" => "Tutup",
        "NOT_OPENED" => "Belum Dibuka",
        _ => "Tidak Diketahui",
    }
}

fn format_pct_delta(current: i64, baseline: i64) -> String {
    if baseline <= 0 {
        return if current > 0 {
            "+100%".to_string()
        } else {
            "0%".to_string()
        };
    }
    let pct = ((current - baseline) as f64 / baseline as f64) * 100.0;
    if pct >= 0.0 {
        format!("+{pct:.1}%")
    } else {
        format!("{pct:.1}%")
    }
}

struct PdfCanvas {
    pages: Vec<Content>,
    cur_y: f32,
    truncated_pages: bool,
}

impl PdfCanvas {
    fn new() -> Self {
        Self {
            pages: vec![Content::new()],
            cur_y: TOP_Y,
            truncated_pages: false,
        }
    }

    fn current_page(&mut self) -> &mut Content {
        self.pages.last_mut().expect("at least one PDF page")
    }

    fn can_add_page(&self) -> bool {
        self.pages.len() < MAX_PAGES
    }

    fn new_page(&mut self) -> bool {
        if !self.can_add_page() {
            self.truncated_pages = true;
            return false;
        }
        self.pages.push(Content::new());
        self.cur_y = TOP_Y;
        true
    }

    fn ensure_space(&mut self, needed: f32) -> bool {
        if self.truncated_pages {
            return false;
        }
        if self.cur_y - needed >= BOTTOM_Y {
            return true;
        }
        self.new_page()
    }

    fn fill_rect(&mut self, x: f32, y_bottom: f32, w: f32, h: f32, fill: Rgb, stroke: Option<Rgb>) {
        let c = self.current_page();
        c.save_state();
        c.set_fill_rgb(fill.0, fill.1, fill.2);
        if let Some(s) = stroke {
            c.set_stroke_rgb(s.0, s.1, s.2);
            c.set_line_width(0.6);
            c.rect(x, y_bottom, w, h);
            c.fill_nonzero_and_stroke();
        } else {
            c.rect(x, y_bottom, w, h);
            c.fill_nonzero();
        }
        c.restore_state();
    }

    fn stroke_line(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, col: Rgb, width: f32) {
        let c = self.current_page();
        c.save_state();
        c.set_stroke_rgb(col.0, col.1, col.2);
        c.set_line_width(width);
        c.move_to(x1, y1);
        c.line_to(x2, y2);
        c.stroke();
        c.restore_state();
    }

    fn draw_text(&mut self, text: &str, x: f32, y: f32, font: FontKind, size: f32, color: Rgb) {
        let bytes = to_winansi_bytes(text);
        let c = self.current_page();
        c.save_state();
        c.set_fill_rgb(color.0, color.1, color.2);
        c.begin_text();
        c.set_font(font.pdf_name(), size);
        c.next_line(x, y);
        c.show(Str(&bytes));
        c.end_text();
        c.restore_state();
    }

    fn draw_text_in_box(
        &mut self,
        text: &str,
        x: f32,
        y: f32,
        max_w: f32,
        font: FontKind,
        size: f32,
        align: Align,
        color: Rgb,
    ) {
        let fitted = truncate_to_width(text, font, size, max_w);
        let draw_x = match align {
            Align::Left => x,
            Align::Right => {
                let w = text_width(&fitted, font, size);
                (x + max_w - w).max(x)
            }
        };
        self.draw_text(&fitted, draw_x, y, font, size, color);
    }

    fn draw_section_heading(&mut self, title: &str) -> bool {
        self.draw_section_heading_with_min(title, 28.0)
    }

    fn draw_section_heading_with_min(&mut self, title: &str, min_after: f32) -> bool {
        if !self.ensure_space(min_after) {
            return false;
        }
        self.cur_y -= 8.0;
        let heading_y = self.cur_y - 11.0;
        self.draw_text(title, MARGIN_X, heading_y, FontKind::Bold, 10.5, COL_BROWN_DARK);
        self.stroke_line(
            MARGIN_X,
            heading_y - 4.0,
            MARGIN_X + CONTENT_W,
            heading_y - 4.0,
            COL_AMBER_BORDER,
            0.9,
        );
        self.cur_y = heading_y - 9.0;
        true
    }

    fn draw_table_header(&mut self, cols: &[ColDef<'_>]) -> bool {
        let row_h = 18.0;
        if !self.ensure_space(row_h) {
            return false;
        }
        let y_bottom = self.cur_y - row_h;
        self.fill_rect(MARGIN_X, y_bottom, CONTENT_W, row_h, COL_BROWN, Some(COL_BROWN));
        let mut x = MARGIN_X;
        let text_y = y_bottom + 5.5;
        for col in cols {
            self.draw_text_in_box(
                col.label,
                x + 4.0,
                text_y,
                (col.width - 8.0).max(4.0),
                FontKind::Bold,
                7.8,
                col.align,
                COL_WHITE,
            );
            x += col.width;
        }
        self.cur_y = y_bottom;
        true
    }

    fn draw_table_row(
        &mut self,
        cols: &[ColDef<'_>],
        cells: &[(&str, FontKind, Rgb)],
        alt: bool,
        highlight_bg: Option<Rgb>,
    ) -> bool {
        if self.truncated_pages {
            return false;
        }
        let row_h = 15.5;
        if self.cur_y - row_h < BOTTOM_Y {
            if !self.new_page() {
                return false;
            }
            if !self.draw_table_header(cols) {
                return false;
            }
        }
        let y_bottom = self.cur_y - row_h;
        let bg = highlight_bg.unwrap_or(if alt { COL_ROW_ALT } else { COL_WHITE });
        self.fill_rect(MARGIN_X, y_bottom, CONTENT_W, row_h, bg, None);
        self.stroke_line(
            MARGIN_X,
            y_bottom,
            MARGIN_X + CONTENT_W,
            y_bottom,
            COL_BORDER,
            0.35,
        );
        let mut x = MARGIN_X;
        let text_y = y_bottom + 4.8;
        for (idx, col) in cols.iter().enumerate() {
            if let Some((txt, font, color)) = cells.get(idx) {
                self.draw_text_in_box(
                    txt,
                    x + 4.0,
                    text_y,
                    (col.width - 8.0).max(4.0),
                    *font,
                    7.6,
                    col.align,
                    *color,
                );
            }
            x += col.width;
        }
        self.cur_y = y_bottom;
        true
    }

    fn draw_note_line(&mut self, text: &str, color: Rgb, size: f32) {
        let lines = wrap_text(text, FontKind::Regular, size, CONTENT_W - 6.0);
        for line in lines {
            if !self.ensure_space(size + 4.0) {
                return;
            }
            self.cur_y -= size + 3.0;
            self.draw_text(&line, MARGIN_X + 2.0, self.cur_y + 1.0, FontKind::Regular, size, color);
        }
    }

    fn finalize_pdf(mut self, business_date_dmy: &str, generated_at_wib: &str) -> AppResult<Vec<u8>> {
        let total_pages = self.pages.len();
        let footer_left = if self.truncated_pages {
            format!(
                "NotaDigital {business_date_dmy} | Halaman dibatasi maks. {MAX_PAGES} hal. (lihat Export CSV)."
            )
        } else {
            format!("NotaDigital - Laporan Harian {business_date_dmy} (Dibuat {generated_at_wib})")
        };
        for (idx, content) in self.pages.iter_mut().enumerate() {
            // Draw page footer strip on each page
            content.save_state();
            content.set_stroke_rgb(COL_BORDER.0, COL_BORDER.1, COL_BORDER.2);
            content.set_line_width(0.5);
            content.move_to(MARGIN_X, 28.0);
            content.line_to(MARGIN_X + CONTENT_W, 28.0);
            content.stroke();

            let left_bytes = to_winansi_bytes(&truncate_to_width(
                &footer_left,
                FontKind::Regular,
                7.5,
                CONTENT_W - 90.0,
            ));
            content.set_fill_rgb(COL_MUTED.0, COL_MUTED.1, COL_MUTED.2);
            content.begin_text();
            content.set_font(FontKind::Regular.pdf_name(), 7.5);
            content.next_line(MARGIN_X, 17.0);
            content.show(Str(&left_bytes));
            content.end_text();

            let right_str = format!("Halaman {} / {}", idx + 1, total_pages);
            let right_w = text_width(&right_str, FontKind::Bold, 7.5);
            let right_bytes = to_winansi_bytes(&right_str);
            content.begin_text();
            content.set_font(FontKind::Bold.pdf_name(), 7.5);
            content.next_line(MARGIN_X + CONTENT_W - right_w, 17.0);
            content.show(Str(&right_bytes));
            content.end_text();
            content.restore_state();
        }

        let mut pdf = Pdf::new();
        let mut next_id = 1_i32;
        let mut alloc = || {
            let r = Ref::new(next_id);
            next_id += 1;
            r
        };

        let catalog_id = alloc();
        let pages_id = alloc();
        let font_reg_id = alloc();
        let font_bold_id = alloc();

        let page_ids: Vec<(Ref, Ref)> = self.pages.iter().map(|_| (alloc(), alloc())).collect();
        let page_refs: Vec<Ref> = page_ids.iter().map(|(p, _)| *p).collect();

        pdf.catalog(catalog_id).pages(pages_id);
        pdf.pages(pages_id).kids(page_refs).count(total_pages as i32);

        pdf.type1_font(font_reg_id)
            .base_font(Name(b"Helvetica"))
            .encoding_predefined(Name(b"WinAnsiEncoding"));
        pdf.type1_font(font_bold_id)
            .base_font(Name(b"Helvetica-Bold"))
            .encoding_predefined(Name(b"WinAnsiEncoding"));

        for ((page_id, content_id), content) in page_ids.into_iter().zip(self.pages) {
            let stream_bytes = content.finish();
            pdf.stream(content_id, &stream_bytes);
            let mut page = pdf.page(page_id);
            page.media_box(Rect::new(0.0, 0.0, PAGE_W, PAGE_H));
            page.parent(pages_id);
            page.contents(content_id);
            let mut resources = page.resources();
            let mut fonts = resources.fonts();
            fonts.pair(Name(b"F1"), font_reg_id);
            fonts.pair(Name(b"F2"), font_bold_id);
        }

        let bytes = pdf.finish();
        if bytes.len() > MAX_PDF_BYTES {
            return Err(AppError::Internal(
                "Ukuran PDF laporan melebihi batas maksimal 2 MB".into(),
            ));
        }
        Ok(bytes)
    }
}

pub fn generate_daily_report_pdf(bundle: &DailyEmailReportBundle) -> AppResult<Vec<u8>> {
    let mut canvas = PdfCanvas::new();
    let rep = &bundle.report;
    let rev = &rep.revenue;
    let date_dmy = format_date_dmy(&rep.business_date);

    // === Header Band ===
    let hdr_h = 54.0;
    let hdr_bottom = canvas.cur_y - hdr_h;
    canvas.fill_rect(MARGIN_X, hdr_bottom, CONTENT_W, hdr_h, COL_BROWN_DARK, None);
    canvas.fill_rect(MARGIN_X, hdr_bottom, CONTENT_W, 4.0, COL_AMBER_HEADER, None);
    canvas.draw_text(
        &truncate_to_width(&bundle.store_name, FontKind::Bold, 14.0, CONTENT_W - 196.0),
        MARGIN_X + 12.0,
        hdr_bottom + 33.0,
        FontKind::Bold,
        14.0,
        COL_WHITE,
    );
    canvas.draw_text(
        "LAPORAN & ANALISA HARIAN",
        MARGIN_X + 12.0,
        hdr_bottom + 15.0,
        FontKind::Regular,
        9.0,
        COL_CREAM,
    );
    canvas.draw_text_in_box(
        &format!("Tanggal: {date_dmy}"),
        MARGIN_X + CONTENT_W - 180.0,
        hdr_bottom + 34.0,
        168.0,
        FontKind::Bold,
        10.0,
        Align::Right,
        COL_WHITE,
    );
    canvas.draw_text_in_box(
        &format!("Status Toko: {}", store_status_label(&rep.store_status)),
        MARGIN_X + CONTENT_W - 180.0,
        hdr_bottom + 17.0,
        168.0,
        FontKind::Regular,
        8.5,
        Align::Right,
        COL_CREAM,
    );
    canvas.cur_y = hdr_bottom - 10.0;

    // === Section 1: Ringkasan Keuangan & Untung ===
    if canvas.draw_section_heading("1. Ringkasan Keuangan & Untung") {
        let card_gap = 8.0;
        let card_w = (CONTENT_W - card_gap) / 2.0;
        let card_h = 62.0;
        if canvas.ensure_space(card_h + 62.0) {
            let y_bot = canvas.cur_y - card_h;

            // Left Card: Untung Penjualan
            let profit_col = if rev.sales_profit < 0 { COL_RED } else { COL_GREEN };
            let profit_bg = if rev.sales_profit < 0 { COL_RED_BG } else { COL_GREEN_BG };
            canvas.fill_rect(MARGIN_X, y_bot, card_w, card_h, profit_bg, Some(COL_BORDER));
            canvas.draw_text(
                "UNTUNG PENJUALAN (Omzet Lunas - Modal Menu)",
                MARGIN_X + 9.0,
                y_bot + 46.0,
                FontKind::Bold,
                7.6,
                COL_BROWN,
            );
            canvas.draw_text(
                &format_idr(rev.sales_profit),
                MARGIN_X + 9.0,
                y_bot + 26.0,
                FontKind::Bold,
                14.0,
                profit_col,
            );
            let margin_str = if rev.paid_total > 0 {
                let pct = (rev.sales_profit as f64 / rev.paid_total as f64) * 100.0;
                format!("Margin: {pct:.1}%")
            } else {
                "Margin: -".to_string()
            };
            canvas.draw_text(
                &truncate_to_width(
                    &format!("Modal: {} | {margin_str}", format_idr(rev.total_cost)),
                    FontKind::Regular,
                    7.4,
                    card_w - 18.0,
                ),
                MARGIN_X + 9.0,
                y_bot + 10.0,
                FontKind::Regular,
                7.4,
                COL_MUTED,
            );

            // Right Card: Arus Kas Bersih
            let right_x = MARGIN_X + card_w + card_gap;
            let cash_col = if rev.net_profit < 0 { COL_RED } else { COL_GREEN };
            canvas.fill_rect(right_x, y_bot, card_w, card_h, COL_CREAM, Some(COL_BORDER));
            canvas.draw_text(
                "ARUS KAS BERSIH (Omzet Lunas - Pengeluaran)",
                right_x + 9.0,
                y_bot + 46.0,
                FontKind::Bold,
                7.6,
                COL_BROWN,
            );
            canvas.draw_text(
                &format_idr(rev.net_profit),
                right_x + 9.0,
                y_bot + 26.0,
                FontKind::Bold,
                14.0,
                cash_col,
            );
            canvas.draw_text(
                &truncate_to_width(
                    &format!(
                        "Omzet: {} | Pengeluaran: {}",
                        format_idr(rev.paid_total),
                        format_idr(rev.total_expenses)
                    ),
                    FontKind::Regular,
                    7.4,
                    card_w - 18.0,
                ),
                right_x + 9.0,
                y_bot + 10.0,
                FontKind::Regular,
                7.4,
                COL_MUTED,
            );

            canvas.cur_y = y_bot - 6.0;

            // Summary metrics box
            let box_h = 46.0;
            let box_bot = canvas.cur_y - box_h;
            canvas.fill_rect(MARGIN_X, box_bot, CONTENT_W, box_h, COL_WHITE, Some(COL_BORDER));
            canvas.draw_text(
                &truncate_to_width(
                    &format!(
                        "Omzet Lunas: {} ({} nota, {} porsi)   |   Tunai: {} ({} nota)   |   QRIS: {} ({} nota)",
                        format_idr(rev.paid_total),
                        rev.paid_count,
                        rev.total_portions_sold,
                        format_idr(rev.cash_total),
                        rev.cash_count,
                        format_idr(rev.qris_total),
                        rev.qris_count
                    ),
                    FontKind::Bold,
                    7.8,
                    CONTENT_W - 16.0,
                ),
                MARGIN_X + 8.0,
                box_bot + 30.0,
                FontKind::Bold,
                7.8,
                COL_BROWN_DARK,
            );
            canvas.draw_text(
                &truncate_to_width(
                    &format!(
                        "Platform/Lainnya: {} ({} nota)   |   Belum Bayar: {} ({} nota)   |   Void: {} ({} nota)   |   Total Diskon: {} ({} nota)",
                        format_idr(rev.other_paid_total),
                        rev.other_paid_count,
                        format_idr(rev.unpaid_total),
                        rev.unpaid_count,
                        format_idr(rev.voided_total),
                        rev.voided_count,
                        format_idr(rev.total_discounts),
                        rev.discounted_orders
                    ),
                    FontKind::Regular,
                    7.5,
                    CONTENT_W - 16.0,
                ),
                MARGIN_X + 8.0,
                box_bot + 14.0,
                FontKind::Regular,
                7.5,
                COL_MUTED,
            );
            canvas.cur_y = box_bot - 4.0;
        }
        canvas.draw_note_line(
            "Catatan: Untung Penjualan dan Arus Kas Bersih dipisah agar pengeluaran harian tidak menggandakan biaya modal menu.",
            COL_MUTED,
            7.2,
        );
    }

    // === Section 2: Analisa Singkat Harian ===
    if canvas.draw_section_heading("2. Analisa Singkat Harian") {
        let vs_yesterday = if bundle.yesterday_paid_count == 0 && bundle.yesterday_paid_total == 0 {
            format!(
                "Vs Kemarin ({}): Kemarin belum ada transaksi lunas.",
                format_date_dmy(&bundle.yesterday_date)
            )
        } else {
            let diff = rev.paid_total - bundle.yesterday_paid_total;
            format!(
                "Vs Kemarin ({}): {} ({}, selisih {}, nota {} vs {}).",
                format_date_dmy(&bundle.yesterday_date),
                format_idr(bundle.yesterday_paid_total),
                format_pct_delta(rev.paid_total, bundle.yesterday_paid_total),
                format_idr(diff),
                rev.paid_count,
                bundle.yesterday_paid_count
            )
        };
        canvas.draw_note_line(&format!("- {vs_yesterday}"), COL_BROWN_DARK, 8.0);

        let vs_prev7 = if bundle.prev7_active_days == 0 {
            "Vs Rata-rata 7 Hari Terakhir: Belum ada hari aktif pembanding.".to_string()
        } else {
            format!(
                "Vs Rata-rata 7 Hari Aktif ({} hari): {} ({}).",
                bundle.prev7_active_days,
                format_idr(bundle.prev7_avg_paid_total),
                format_pct_delta(rev.paid_total, bundle.prev7_avg_paid_total)
            )
        };
        canvas.draw_note_line(&format!("- {vs_prev7}"), COL_BROWN_DARK, 8.0);

        let peak_str = if bundle.peak_hours.is_empty() {
            "Belum ada transaksi lunas.".to_string()
        } else {
            bundle
                .peak_hours
                .iter()
                .take(3)
                .map(|p| {
                    format!(
                        "{:02}:00-{:02}:59 WIB ({} nota, {})",
                        p.hour,
                        p.hour,
                        p.order_count,
                        format_idr(p.paid_total)
                    )
                })
                .collect::<Vec<_>>()
                .join("; ")
        };
        canvas.draw_note_line(&format!("- Jam Ramai (WIB): {peak_str}"), COL_BROWN_DARK, 8.0);

        let mut top_menus: Vec<_> = rep
            .sales_by_menu
            .iter()
            .filter(|m| m.paid_quantity > 0)
            .collect();
        top_menus.sort_by(|a, b| {
            b.paid_quantity
                .cmp(&a.paid_quantity)
                .then(b.paid_revenue.cmp(&a.paid_revenue))
        });
        let top_str = if top_menus.is_empty() {
            "Belum ada penjualan menu lunas.".to_string()
        } else {
            top_menus
                .into_iter()
                .take(5)
                .map(|m| format!("{} ({} porsi, {})", m.menu_name, m.paid_quantity, format_idr(m.paid_revenue)))
                .collect::<Vec<_>>()
                .join("; ")
        };
        canvas.draw_note_line(&format!("- Top Menu: {top_str}"), COL_BROWN_DARK, 8.0);

        // Build operational/financial alerts (stores `(bullet, is_loss_alert)` so wrapped lines keep color)
        let mut alerts: Vec<(String, bool)> = Vec::new();
        if rev.unset_cost_qty > 0 {
            alerts.push((
                format!(
                    "Modal menu belum diisi pada {} porsi ({} menu); Untung Penjualan masih perkiraan sementara.",
                    rev.unset_cost_qty, rev.unset_cost_menu_count
                ),
                false,
            ));
        }
        let loss_menus: Vec<String> = rep
            .sales_by_menu
            .iter()
            .filter(|m| m.paid_quantity > 0 && m.paid_profit < 0)
            .map(|m| format!("{} ({})", m.menu_name, format_idr(m.paid_profit)))
            .collect();
        if !loss_menus.is_empty() {
            let shown = loss_menus.iter().take(8).cloned().collect::<Vec<_>>().join(", ");
            let extra = if loss_menus.len() > 8 {
                format!(", ... (+{} menu lain)", loss_menus.len() - 8)
            } else {
                String::new()
            };
            alerts.push((
                format!("!!! Menu dengan untung negatif (jual rugi): {shown}{extra}"),
                true,
            ));
        }
        let variance_items: Vec<String> = rep
            .stock_reconciliation
            .iter()
            .filter_map(|s| match s.variance {
                Some(v) if v != 0 => {
                    let sign = if v > 0 { format!("+{v}") } else { v.to_string() };
                    Some(format!("{} ({sign} {})", s.stock_name, s.unit))
                }
                _ => None,
            })
            .collect();
        if !variance_items.is_empty() {
            let shown = variance_items
                .iter()
                .take(8)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ");
            let extra = if variance_items.len() > 8 {
                format!(", ... (+{} item lain)", variance_items.len() - 8)
            } else {
                String::new()
            };
            alerts.push((
                format!(
                    "Selisih stok opname pada {} item: {shown}{extra}",
                    variance_items.len()
                ),
                false,
            ));
        }
        if rep.store_status == "OPEN" {
            alerts.push((
                "Toko masih berstatus BUKA saat laporan dikirim.".to_string(),
                false,
            ));
        }
        if rev.unpaid_count > 0 {
            alerts.push((
                format!(
                    "Masih terdapat {} nota Belum Bayar senilai {}.",
                    rev.unpaid_count,
                    format_idr(rev.unpaid_total)
                ),
                false,
            ));
        }

        if !alerts.is_empty() {
            const MAX_ALERT_LINES: usize = 16;
            let mut wrapped_alerts: Vec<(String, bool)> = Vec::new();
            for (text, is_loss) in &alerts {
                for line in wrap_text(&format!("* {text}"), FontKind::Regular, 7.8, CONTENT_W - 20.0) {
                    if wrapped_alerts.len() < MAX_ALERT_LINES {
                        wrapped_alerts.push((line, *is_loss));
                    }
                }
            }
            let box_h = 18.0 + (wrapped_alerts.len() as f32) * 10.5;
            if canvas.ensure_space(box_h + 6.0) {
                canvas.cur_y -= 4.0;
                let box_bot = canvas.cur_y - box_h;
                canvas.fill_rect(MARGIN_X, box_bot, CONTENT_W, box_h, COL_AMBER_BG, Some(COL_AMBER_BORDER));
                canvas.draw_text(
                    "PERINGATAN & CATATAN PENTING",
                    MARGIN_X + 8.0,
                    canvas.cur_y - 12.0,
                    FontKind::Bold,
                    8.0,
                    COL_AMBER_HEADER,
                );
                let mut line_y = canvas.cur_y - 24.0;
                for (line, is_loss) in &wrapped_alerts {
                    let color = if *is_loss { COL_RED } else { COL_BROWN_DARK };
                    canvas.draw_text(line, MARGIN_X + 8.0, line_y, FontKind::Regular, 7.7, color);
                    line_y -= 10.5;
                }
                canvas.cur_y = box_bot - 4.0;
            }
        }
    }

    // === Section 3: Penjualan per Saluran (Channel) ===
    if canvas.draw_section_heading_with_min("3. Penjualan per Saluran (Channel)", 62.0) {
        if rep.sales_by_channel.is_empty() {
            canvas.draw_note_line("Tidak ada penjualan pada tanggal ini.", COL_MUTED, 8.0);
        } else {
            let cols = [
                ColDef { label: "Saluran", width: 155.28, align: Align::Left },
                ColDef { label: "Nota", width: 55.0, align: Align::Right },
                ColDef { label: "Lunas", width: 55.0, align: Align::Right },
                ColDef { label: "Blm Byr", width: 58.0, align: Align::Right },
                ColDef { label: "Omzet Lunas", width: 102.0, align: Align::Right },
                ColDef { label: "Omzet Total", width: 102.0, align: Align::Right },
            ];
            if canvas.draw_table_header(&cols) {
                for (i, ch) in rep.sales_by_channel.iter().take(CAP_CHANNELS).enumerate() {
                    let ord_s = ch.order_count.to_string();
                    let paid_c = ch.paid_count.to_string();
                    let unp_c = ch.unpaid_count.to_string();
                    let paid_r = format_idr(ch.paid_revenue);
                    let tot_r = format_idr(ch.total_revenue);
                    if !canvas.draw_table_row(
                        &cols,
                        &[
                            (&ch.channel_name, FontKind::Bold, COL_BROWN_DARK),
                            (&ord_s, FontKind::Regular, COL_BROWN_DARK),
                            (&paid_c, FontKind::Regular, COL_GREEN),
                            (&unp_c, FontKind::Regular, COL_MUTED),
                            (&paid_r, FontKind::Bold, COL_BROWN_DARK),
                            (&tot_r, FontKind::Regular, COL_MUTED),
                        ],
                        i % 2 == 1,
                        None,
                    ) {
                        break;
                    }
                }
                if rep.sales_by_channel.len() > CAP_CHANNELS {
                    canvas.draw_note_line(
                        &format!(
                            "... dan {} saluran lainnya (lihat Export CSV).",
                            rep.sales_by_channel.len() - CAP_CHANNELS
                        ),
                        COL_MUTED,
                        7.5,
                    );
                }
            }
        }
    }

    // === Section 4: Penjualan Lunas & Untung per Menu ===
    if canvas.draw_section_heading_with_min("4. Penjualan Lunas & Untung per Menu", 62.0) {
        let paid_menus: Vec<_> = rep
            .sales_by_menu
            .iter()
            .filter(|m| m.paid_quantity > 0)
            .collect();
        if paid_menus.is_empty() {
            canvas.draw_note_line("Belum ada item menu lunas terjual pada tanggal ini.", COL_MUTED, 8.0);
        } else {
            let cols = [
                ColDef { label: "Menu", width: 173.28, align: Align::Left },
                ColDef { label: "Porsi", width: 52.0, align: Align::Right },
                ColDef { label: "Omzet Lunas", width: 96.0, align: Align::Right },
                ColDef { label: "Modal Lunas", width: 96.0, align: Align::Right },
                ColDef { label: "Untung Menu", width: 110.0, align: Align::Right },
            ];
            if canvas.draw_table_header(&cols) {
                for (i, m) in paid_menus.iter().take(CAP_MENUS).enumerate() {
                    let is_loss = m.paid_quantity > 0 && m.paid_profit < 0;
                    let name_label = if is_loss {
                        format!("!!! {}", m.menu_name)
                    } else if m.has_unset_cost {
                        format!("{} *", m.menu_name)
                    } else {
                        m.menu_name.clone()
                    };
                    let qty_s = m.paid_quantity.to_string();
                    let rev_s = format_idr(m.paid_revenue);
                    let cost_s = if m.has_unset_cost && m.paid_cost == 0 {
                        "Belum diisi".to_string()
                    } else if m.has_unset_cost {
                        format!("{}*", format_idr(m.paid_cost))
                    } else {
                        format_idr(m.paid_cost)
                    };
                    let profit_s = if m.has_unset_cost && m.paid_cost == 0 {
                        "-".to_string()
                    } else if m.has_unset_cost {
                        format!("~{}", format_idr(m.paid_profit))
                    } else {
                        format_idr(m.paid_profit)
                    };
                    let name_col = if is_loss { COL_RED } else { COL_BROWN_DARK };
                    let profit_col = if is_loss {
                        COL_RED
                    } else if m.paid_profit > 0 {
                        COL_GREEN
                    } else {
                        COL_MUTED
                    };
                    let bg = if is_loss { Some(COL_RED_BG) } else { None };
                    if !canvas.draw_table_row(
                        &cols,
                        &[
                            (&name_label, if is_loss { FontKind::Bold } else { FontKind::Regular }, name_col),
                            (&qty_s, FontKind::Regular, COL_BROWN_DARK),
                            (&rev_s, FontKind::Regular, COL_BROWN_DARK),
                            (&cost_s, FontKind::Regular, COL_MUTED),
                            (&profit_s, FontKind::Bold, profit_col),
                        ],
                        i % 2 == 1,
                        bg,
                    ) {
                        break;
                    }
                }
                if paid_menus.len() > CAP_MENUS {
                    canvas.draw_note_line(
                        &format!(
                            "... dan {} menu lainnya (lihat Export CSV).",
                            paid_menus.len() - CAP_MENUS
                        ),
                        COL_MUTED,
                        7.5,
                    );
                }
            }
            canvas.draw_note_line(
                "Catatan: Kolom Untung Menu dihitung dari harga menu sebelum potongan promo/voucher tingkat nota. Tanda (*) menandakan sebagian/seluruh modal belum diisi; tanda (!!!) menandakan jual rugi.",
                COL_MUTED,
                7.2,
            );
        }
    }

    // === Section 5: Rekap Diskon (Promo Instan & Voucher Terpisah) ===
    if canvas.draw_section_heading("5. Rekap Diskon (Promo Instan & Voucher Terpisah)") {
        let discount_cols = [
            ColDef { label: "Nama Program", width: 315.28, align: Align::Left },
            ColDef { label: "Jumlah Nota", width: 92.0, align: Align::Right },
            ColDef { label: "Total Diskon", width: 120.0, align: Align::Right },
        ];

        canvas.draw_note_line("5a. Promo Instan:", COL_BROWN, 8.2);
        if rep.promo_summary.is_empty() {
            canvas.draw_note_line("Tidak ada pemakaian Promo Instan pada tanggal ini.", COL_MUTED, 7.8);
        } else if canvas.draw_table_header(&discount_cols) {
            for (i, p) in rep.promo_summary.iter().take(CAP_DISCOUNTS).enumerate() {
                let cnt_s = p.order_count.to_string();
                let disc_s = format_idr(p.total_discount);
                if !canvas.draw_table_row(
                    &discount_cols,
                    &[
                        (&p.promo_name, FontKind::Regular, COL_BROWN_DARK),
                        (&cnt_s, FontKind::Regular, COL_BROWN_DARK),
                        (&disc_s, FontKind::Bold, COL_AMBER_HEADER),
                    ],
                    i % 2 == 1,
                    None,
                ) {
                    break;
                }
            }
            if rep.promo_summary.len() > CAP_DISCOUNTS {
                canvas.draw_note_line(
                    &format!(
                        "... dan {} promo lainnya (lihat Export CSV).",
                        rep.promo_summary.len() - CAP_DISCOUNTS
                    ),
                    COL_MUTED,
                    7.5,
                );
            }
        }

        canvas.draw_note_line("5b. Voucher:", COL_BROWN, 8.2);
        if rep.voucher_summary.is_empty() {
            canvas.draw_note_line("Tidak ada penukaran Voucher pada tanggal ini.", COL_MUTED, 7.8);
        } else if canvas.draw_table_header(&discount_cols) {
            for (i, v) in rep.voucher_summary.iter().take(CAP_DISCOUNTS).enumerate() {
                let cnt_s = v.order_count.to_string();
                let disc_s = format_idr(v.total_discount);
                if !canvas.draw_table_row(
                    &discount_cols,
                    &[
                        (&v.campaign_name, FontKind::Regular, COL_BROWN_DARK),
                        (&cnt_s, FontKind::Regular, COL_BROWN_DARK),
                        (&disc_s, FontKind::Bold, COL_AMBER_HEADER),
                    ],
                    i % 2 == 1,
                    None,
                ) {
                    break;
                }
            }
            if rep.voucher_summary.len() > CAP_DISCOUNTS {
                canvas.draw_note_line(
                    &format!(
                        "... dan {} voucher lainnya (lihat Export CSV).",
                        rep.voucher_summary.len() - CAP_DISCOUNTS
                    ),
                    COL_MUTED,
                    7.5,
                );
            }
        }
    }

    // === Section 6: Pengeluaran Harian ===
    if canvas.draw_section_heading_with_min("6. Pengeluaran Harian", 62.0) {
        if rep.expenses.is_empty() {
            canvas.draw_note_line("Tidak ada catatan pengeluaran pada tanggal ini.", COL_MUTED, 8.0);
        } else {
            let cols = [
                ColDef { label: "Kategori", width: 120.0, align: Align::Left },
                ColDef { label: "Keterangan", width: 225.28, align: Align::Left },
                ColDef { label: "Dicatat Oleh", width: 82.0, align: Align::Left },
                ColDef { label: "Nominal", width: 100.0, align: Align::Right },
            ];
            if canvas.draw_table_header(&cols) {
                for (i, e) in rep.expenses.iter().take(CAP_EXPENSES).enumerate() {
                    let amt_s = format_idr(e.amount);
                    let note = if e.notes.trim().is_empty() {
                        e.title.clone()
                    } else {
                        format!("{} ({})", e.title, e.notes.trim())
                    };
                    if !canvas.draw_table_row(
                        &cols,
                        &[
                            (&e.category, FontKind::Bold, COL_BROWN_DARK),
                            (&note, FontKind::Regular, COL_BROWN_DARK),
                            (&e.created_by_username, FontKind::Regular, COL_MUTED),
                            (&amt_s, FontKind::Bold, COL_RED),
                        ],
                        i % 2 == 1,
                        None,
                    ) {
                        break;
                    }
                }
                if rep.expenses.len() > CAP_EXPENSES {
                    canvas.draw_note_line(
                        &format!(
                            "... dan {} catatan pengeluaran lainnya (lihat Export CSV).",
                            rep.expenses.len() - CAP_EXPENSES
                        ),
                        COL_MUTED,
                        7.5,
                    );
                }
            }
            canvas.draw_note_line(
                &format!("Total Pengeluaran Harian: {}", format_idr(rev.total_expenses)),
                COL_BROWN_DARK,
                8.2,
            );
        }
    }

    // === Section 7: Rekonsiliasi Stok Harian ===
    if canvas.draw_section_heading_with_min("7. Rekonsiliasi Stok Harian", 62.0) {
        if rep.store_status == "NOT_OPENED" && !bundle.has_stock_snapshots {
            canvas.draw_note_line(
                "Tidak ada snapshot stok (toko tidak dibuka pada tanggal ini).",
                COL_MUTED,
                8.0,
            );
        } else if rep.stock_reconciliation.is_empty() {
            canvas.draw_note_line("Tidak ada data rekonsiliasi stok pada tanggal ini.", COL_MUTED, 8.0);
        } else {
            let cols = [
                ColDef { label: "Item Stok (Satuan)", width: 162.28, align: Align::Left },
                ColDef { label: "Awal", width: 45.0, align: Align::Right },
                ColDef { label: "+Restock", width: 52.0, align: Align::Right },
                ColDef { label: "-Jual", width: 46.0, align: Align::Right },
                ColDef { label: "Void", width: 42.0, align: Align::Right },
                ColDef { label: "Sisa Sis", width: 55.0, align: Align::Right },
                ColDef { label: "Fisik", width: 55.0, align: Align::Right },
                ColDef { label: "Selisih", width: 70.0, align: Align::Right },
            ];
            if canvas.draw_table_header(&cols) {
                for (i, st) in rep.stock_reconciliation.iter().take(CAP_STOCKS).enumerate() {
                    let name_s = format!("{} ({})", st.stock_name, st.unit);
                    let init_s = st.initial_stock.to_string();
                    let rest_s = st.restocked_qty.to_string();
                    let sold_s = st.sold_qty.to_string();
                    let void_s = st.voided_qty.to_string();
                    let sys_s = st.system_remaining.to_string();
                    let phys_s = st
                        .physical_stock
                        .map(|v| v.to_string())
                        .unwrap_or_else(|| "-".to_string());
                    let (var_s, var_col, bg) = match st.variance {
                        Some(v) if v < 0 => (format!("{v}"), COL_RED, Some(COL_RED_BG)),
                        Some(v) if v > 0 => (format!("+{v}"), COL_AMBER_HEADER, Some(COL_AMBER_BG)),
                        Some(_) => ("0".to_string(), COL_GREEN, None),
                        None => ("-".to_string(), COL_MUTED, None),
                    };
                    if !canvas.draw_table_row(
                        &cols,
                        &[
                            (&name_s, FontKind::Regular, COL_BROWN_DARK),
                            (&init_s, FontKind::Regular, COL_BROWN_DARK),
                            (&rest_s, FontKind::Regular, COL_BROWN_DARK),
                            (&sold_s, FontKind::Regular, COL_BROWN_DARK),
                            (&void_s, FontKind::Regular, COL_MUTED),
                            (&sys_s, FontKind::Bold, COL_BROWN_DARK),
                            (&phys_s, FontKind::Regular, COL_BROWN_DARK),
                            (&var_s, FontKind::Bold, var_col),
                        ],
                        i % 2 == 1,
                        bg,
                    ) {
                        break;
                    }
                }
                if rep.stock_reconciliation.len() > CAP_STOCKS {
                    canvas.draw_note_line(
                        &format!(
                            "... dan {} item stok lainnya (lihat Export CSV).",
                            rep.stock_reconciliation.len() - CAP_STOCKS
                        ),
                        COL_MUTED,
                        7.5,
                    );
                }
            }
        }
    }

    // Note: truncation notice is already emitted into page footers inside `finalize_pdf`.
    canvas.finalize_pdf(&date_dmy, &bundle.generated_at_wib)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{
        ChannelSalesSummary, DailyExpense, MenuSalesSummary, PromoUsageSummary, RevenueSummary,
        StockReconciliationRow, VoucherUsageSummary,
    };

    fn sample_bundle(menu_count: usize) -> DailyEmailReportBundle {
        let menus: Vec<MenuSalesSummary> = (0..menu_count)
            .map(|idx| MenuSalesSummary {
                menu_item_id: (idx + 1) as i64,
                menu_name: if idx == 0 {
                    "Paket Ayam Bakar Spesial".into()
                } else if idx == 1 {
                    "Tahu Goreng Cuci Gudang".into()
                } else {
                    format!("Menu Harian Ke-{}", idx + 1)
                },
                quantity_sold: 5,
                total_revenue: 50_000,
                paid_revenue: 50_000,
                unpaid_revenue: 0,
                paid_quantity: 5,
                paid_cost: if idx == 1 { 65_000 } else { 30_000 },
                paid_profit: if idx == 1 { -15_000 } else { 20_000 },
                has_unset_cost: idx == 2,
            })
            .collect();

        DailyEmailReportBundle {
            store_name: "Nasi Uduk 22 Kosambi — Mpok Indri 🌶️".into(),
            generated_at_wib: "02-12-2026 23:30:05 WIB".into(),
            report: DailyReportResponse {
                business_date: "2026-12-02".into(),
                store_status: "CLOSED".into(),
                revenue: RevenueSummary {
                    paid_total: 420_000,
                    paid_count: 14,
                    cash_total: 250_000,
                    cash_count: 8,
                    qris_total: 120_000,
                    qris_count: 4,
                    other_paid_total: 50_000,
                    other_paid_count: 2,
                    unpaid_total: 0,
                    unpaid_count: 0,
                    voided_total: 15_000,
                    voided_count: 1,
                    total_portions_sold: 25,
                    total_discounts: 20_000,
                    discounted_orders: 3,
                    total_cost: 210_000,
                    sales_profit: 210_000,
                    unset_cost_qty: 2,
                    unset_cost_menu_count: 1,
                    total_expenses: 95_000,
                    net_profit: 325_000,
                },
                sales_by_channel: vec![ChannelSalesSummary {
                    channel_name: "Regular".into(),
                    order_count: 12,
                    paid_count: 12,
                    unpaid_count: 0,
                    total_revenue: 370_000,
                    paid_revenue: 370_000,
                    unpaid_revenue: 0,
                }],
                sales_by_menu: menus,
                promo_summary: vec![PromoUsageSummary {
                    promo_name: "Diskon Sarapan".into(),
                    order_count: 2,
                    total_discount: 10_000,
                }],
                voucher_summary: vec![VoucherUsageSummary {
                    campaign_name: "Voucher Pelanggan".into(),
                    order_count: 1,
                    total_discount: 10_000,
                }],
                expenses: vec![DailyExpense {
                    id: 1,
                    business_date: "2026-12-02".into(),
                    title: "Beli santan & beras".into(),
                    category: "Bahan Baku".into(),
                    amount: 95_000,
                    notes: String::new(),
                    created_by_user_id: Some(1),
                    created_by_username: "owner1".into(),
                    created_at: "2026-12-02T09:00:00+07:00".into(),
                }],
                stock_reconciliation: vec![StockReconciliationRow {
                    stock_item_id: 1,
                    stock_name: "Nasi Uduk".into(),
                    unit: "porsi".into(),
                    initial_stock: 40,
                    restocked_qty: 10,
                    sold_qty: 25,
                    voided_qty: 1,
                    system_remaining: 25,
                    current_stock: 0,
                    physical_stock: Some(24),
                    variance: Some(-1),
                    notes: String::new(),
                }],
            },
            has_stock_snapshots: true,
            has_stock_movements: true,
            is_zero_activity: false,
            yesterday_date: "2026-12-01".into(),
            yesterday_paid_total: 350_000,
            yesterday_paid_count: 11,
            prev7_active_days: 6,
            prev7_avg_paid_total: 380_000,
            peak_hours: vec![PeakHourStatPdf {
                hour: 19,
                order_count: 7,
                paid_total: 210_000,
            }],
        }
    }

    #[test]
    fn sanitize_and_currency_helpers_work() {
        assert_eq!(sanitize_pdf_text("Nasi — Spesial\n🔥"), "Nasi - Spesial ?");
        assert_eq!(sanitize_pdf_text("café (abc\\def)"), "café (abc\\def)");
        assert_eq!(format_idr(0), "Rp 0");
        assert_eq!(format_idr(1_250_000), "Rp 1.250.000");
        assert_eq!(format_idr(-15_000), "-Rp 15.000");
        assert_eq!(format_idr(i64::MIN), "-Rp 9.223.372.036.854.775.808");
    }

    #[test]
    fn generates_valid_multipage_pdf() {
        let single = generate_daily_report_pdf(&sample_bundle(5)).expect("valid small pdf");
        let text_single = String::from_utf8_lossy(&single);
        assert!(text_single.starts_with("%PDF-"));
        assert!(text_single.trim_end().ends_with("%%EOF"));
        assert!(text_single.contains("!!! Tahu Goreng Cuci Gudang"));
        assert!(text_single.contains("Halaman 1 / "));

        let multi = generate_daily_report_pdf(&sample_bundle(80)).expect("valid multipage pdf");
        let text_multi = String::from_utf8_lossy(&multi);
        assert!(text_multi.starts_with("%PDF-"));
        assert!(text_multi.trim_end().ends_with("%%EOF"));
        assert!(text_multi.contains("Halaman 3 / "));

        // Trigger page-cap truncation cleanly (>20 pages -> capped at 20 with footer note)
        let mut huge = sample_bundle(CAP_MENUS);
        huge.report.expenses = (0..CAP_EXPENSES)
            .map(|idx| DailyExpense {
                id: (idx + 1) as i64,
                business_date: "2026-12-02".into(),
                title: format!("Belanja #{idx}"),
                category: "Operasional".into(),
                amount: 1000,
                notes: String::new(),
                created_by_user_id: None,
                created_by_username: "owner1".into(),
                created_at: "2026-12-02T09:00:00+07:00".into(),
            })
            .collect();
        huge.report.stock_reconciliation = (0..CAP_STOCKS)
            .map(|idx| StockReconciliationRow {
                stock_item_id: (idx + 1) as i64,
                stock_name: format!("Stok Item #{idx}"),
                unit: "pcs".into(),
                initial_stock: 10,
                restocked_qty: 0,
                sold_qty: 2,
                voided_qty: 0,
                system_remaining: 8,
                current_stock: 8,
                physical_stock: Some(7),
                variance: Some(-1),
                notes: String::new(),
            })
            .collect();
        let huge_pdf = generate_daily_report_pdf(&huge).expect("large capped pdf succeeds");
        assert!(String::from_utf8_lossy(&huge_pdf).starts_with("%PDF-"));

        // Directly trigger MAX_PAGES (20) truncation and confirm footer notice is emitted
        let mut overflow_canvas = PdfCanvas::new();
        for idx in 0..1600 {
            overflow_canvas.draw_note_line(&format!("Baris uji batas halaman #{idx}"), COL_BROWN, 9.0);
        }
        let capped = overflow_canvas
            .finalize_pdf("02-12-2026", "02-12-2026 23:30:05 WIB")
            .expect("page-capped pdf succeeds");
        let text_capped = String::from_utf8_lossy(&capped);
        assert!(text_capped.contains("Halaman 20 / 20"));
        assert!(text_capped.contains("dibatasi maks. 20 hal."));

        // NOT_OPENED with expense must omit synthetic fallback stock rows
        let mut exp_only = sample_bundle(0);
        exp_only.report.store_status = "NOT_OPENED".into();
        exp_only.has_stock_snapshots = false;
        let exp_pdf = generate_daily_report_pdf(&exp_only).expect("expense-only unopened pdf");
        let text_exp = String::from_utf8_lossy(&exp_pdf);
        assert!(text_exp.contains("Tidak ada snapshot stok"));
    }
}
