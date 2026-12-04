use std::collections::{BTreeSet, HashMap};

use axum::{
    body::Bytes,
    extract::{Path, Query, State},
    http::StatusCode,
    Json,
};
use serde::Deserialize;
use sqlx::FromRow;

use crate::{
    auth::{AuthUser, Role},
    db::{
        begin_write_tx, ensure_daily_stock_snapshot, get_store_day_status_tx, now_business_and_iso,
        parse_business_date,
    },
    error::{AppError, AppResult},
    models::{
        AppliedPromotionDetail, ApplyOrderPromoRequest, CreateOrderRequest, MenuItemRow,
        OrderDetail, OrderEditLog, OrderItemDetail, OrderRow, PayOrderRequest, PromotionRow,
        SalesChannel, StockItem, UpdateOrderRequest, VoidOrderRequest,
    },
    AppState,
};

const MAX_ORDER_ITEMS: usize = 200;
const MAX_ITEM_QTY: i64 = 10_000;

fn format_rupiah_id(amount: i64) -> String {
    let neg = amount < 0;
    let digits = amount.unsigned_abs().to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 + 1);
    if neg {
        out.push('-');
    }
    for (idx, ch) in digits.chars().enumerate() {
        if idx > 0 && (digits.len() - idx).is_multiple_of(3) {
            out.push('.');
        }
        out.push(ch);
    }
    out
}

#[derive(Debug, Deserialize)]
pub struct OrderQuery {
    pub date: Option<String>,
    pub status: Option<String>,
    pub channel_id: Option<i64>,
}

#[derive(Debug, FromRow)]
struct StockReqRow {
    stock_item_id: i64,
    qty_per_unit: i64,
}

#[derive(Debug, FromRow)]
struct OrderStockDeductionRow {
    stock_item_id: i64,
    quantity: i64,
}

pub async fn create_order(
    auth: AuthUser,
    State(state): State<AppState>,
    Json(req): Json<CreateOrderRequest>,
) -> AppResult<(StatusCode, Json<OrderDetail>)> {
    auth.require_roles(&[Role::Waiter, Role::Cashier, Role::Owner, Role::Admin])?;
    if req.items.is_empty() {
        return Err(AppError::Validation(
            "Nota harus memiliki minimal 1 item makanan/minuman".into(),
        ));
    }
    if req.items.len() > MAX_ORDER_ITEMS {
        return Err(AppError::Validation(format!(
            "Jumlah baris item dalam satu nota maksimal {MAX_ORDER_ITEMS}"
        )));
    }

    let mut requested_menu_totals: HashMap<i64, i64> = HashMap::new();
    for item in &req.items {
        if item.quantity <= 0 || item.quantity > MAX_ITEM_QTY {
            return Err(AppError::Validation(format!(
                "Jumlah pesanan setiap item harus antara 1 hingga {MAX_ITEM_QTY}"
            )));
        }
        let entry = requested_menu_totals.entry(item.menu_item_id).or_insert(0);
        *entry = entry
            .checked_add(item.quantity)
            .ok_or_else(|| AppError::Validation("Total jumlah pesanan melebihi batas".into()))?;
    }

    let (today, now) = now_business_and_iso();
    let customer_label: String = req
        .customer_label
        .unwrap_or_default()
        .trim()
        .chars()
        .take(120)
        .collect();
    // Waiter identity is strictly locked to the authenticated user's username
    let waiter_name = auth.username.clone();
    let notes: String = req
        .notes
        .unwrap_or_default()
        .trim()
        .chars()
        .take(500)
        .collect();

    let mut tx = begin_write_tx(&state.pool).await?;

    // Store must be OPEN for today before any orders can be created
    let store_status = get_store_day_status_tx(&mut tx, &today).await?;
    if store_status == "NOT_OPENED" {
        return Err(AppError::Conflict(
            "Toko belum dibuka hari ini. Pemilik/Admin harus mengisi stok awal dan membuka toko terlebih dahulu."
                .into(),
        ));
    }
    if store_status == "CLOSED" {
        return Err(AppError::Conflict(
            "Toko hari ini sudah ditutup. Tidak dapat membuat nota baru.".into(),
        ));
    }

    // Resolve single sales channel (defaults to 'regular')
    let channel: Option<SalesChannel> = match req.channel_id {
        Some(cid) => {
            sqlx::query_as("SELECT * FROM sales_channels WHERE id = ?")
                .bind(cid)
                .fetch_optional(&mut *tx)
                .await?
        }
        None => {
            sqlx::query_as("SELECT * FROM sales_channels WHERE code = 'regular' LIMIT 1")
                .fetch_optional(&mut *tx)
                .await?
        }
    };
    let channel = channel.ok_or_else(|| {
        AppError::Validation("Channel penjualan tidak ditemukan".into())
    })?;
    if channel.is_active == 0 {
        return Err(AppError::Validation(format!(
            "Channel '{}' sedang tidak aktif",
            channel.name
        )));
    }

    // Fetch menus and aggregate total required quantity per stock_item_id using checked arithmetic
    let mut menu_map: HashMap<i64, MenuItemRow> = HashMap::new();
    let mut required_stock_totals: HashMap<i64, i64> = HashMap::new();

    for (&menu_id, &total_qty) in &requested_menu_totals {
        let menu: Option<MenuItemRow> = sqlx::query_as(
            "SELECT id, name, category, price, is_active, created_at, updated_at FROM menu_items WHERE id = ?",
        )
        .bind(menu_id)
        .fetch_optional(&mut *tx)
        .await?;

        let menu = menu.ok_or_else(|| {
            AppError::NotFound(format!("Menu dengan ID #{menu_id} tidak ditemukan"))
        })?;

        if menu.is_active == 0 {
            return Err(AppError::Validation(format!(
                "Menu '{}' sedang tidak aktif",
                menu.name
            )));
        }

        let reqs: Vec<StockReqRow> = sqlx::query_as(
            "SELECT stock_item_id, qty_per_unit FROM menu_stock_requirements WHERE menu_item_id = ?",
        )
        .bind(menu_id)
        .fetch_all(&mut *tx)
        .await?;

        if reqs.is_empty() {
            return Err(AppError::Validation(format!(
                "Menu '{}' belum terhubung ke item stok manapun",
                menu.name
            )));
        }

        for r in reqs {
            let needed = r
                .qty_per_unit
                .checked_mul(total_qty)
                .ok_or_else(|| AppError::Validation("Jumlah stok terlalu besar".into()))?;
            let stock_total = required_stock_totals.entry(r.stock_item_id).or_insert(0);
            *stock_total = stock_total
                .checked_add(needed)
                .ok_or_else(|| AppError::Validation("Total kebutuhan stok terlalu besar".into()))?;
        }

        menu_map.insert(menu_id, menu);
    }

    // Validate all linked stock items exist, are active, and have sufficient stock
    let mut stock_map: HashMap<i64, StockItem> = HashMap::new();
    for (&stock_id, &needed_qty) in &required_stock_totals {
        let stock: Option<StockItem> = sqlx::query_as("SELECT * FROM stock_items WHERE id = ?")
            .bind(stock_id)
            .fetch_optional(&mut *tx)
            .await?;

        let stock = stock.ok_or_else(|| {
            AppError::NotFound(format!("Item stok #{stock_id} tidak ditemukan"))
        })?;

        if stock.is_active == 0 {
            return Err(AppError::Validation(format!(
                "Item stok '{}' sedang tidak aktif",
                stock.name
            )));
        }

        if stock.current_stock < needed_qty {
            return Err(AppError::InsufficientStock {
                menu_name: stock.name,
                available: stock.current_stock,
                requested: needed_qty,
            });
        }

        stock_map.insert(stock_id, stock);
    }

    // Calculate total amount safely
    let mut total_amount: i64 = 0;
    for item in &req.items {
        let menu = &menu_map[&item.menu_item_id];
        let line_total = menu
            .price
            .checked_mul(item.quantity)
            .ok_or_else(|| AppError::Validation("Total harga melebihi batas".into()))?;
        total_amount = total_amount
            .checked_add(line_total)
            .ok_or_else(|| AppError::Validation("Total nota melebihi batas".into()))?;
    }

    // Generate sequential daily order number: NOTA-YYYYMMDD-001
    let existing_count: (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM orders WHERE business_date = ?")
            .bind(&today)
            .fetch_one(&mut *tx)
            .await?;
    let date_compact = today.replace('-', "");
    let order_number = format!("NOTA-{}-{:03}", date_compact, existing_count.0 + 1);

    let is_auto_paid = channel.is_auto_paid != 0;
    let initial_status = if is_auto_paid { "PAID" } else { "UNPAID" };
    let paid_at: Option<&str> = if is_auto_paid { Some(&now) } else { None };

    let order_res = sqlx::query(
        r#"
        INSERT INTO orders (
            order_number, business_date, channel_id, channel_name_snapshot,
            customer_label, waiter_name, created_by_user_id, notes, status,
            subtotal_amount, discount_amount, total_amount, created_at, paid_at
        )
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 0, ?, ?, ?)
        "#,
    )
    .bind(&order_number)
    .bind(&today)
    .bind(channel.id)
    .bind(&channel.name)
    .bind(&customer_label)
    .bind(&waiter_name)
    .bind(auth.id)
    .bind(&notes)
    .bind(initial_status)
    .bind(total_amount)
    .bind(total_amount)
    .bind(&now)
    .bind(paid_at)
    .execute(&mut *tx)
    .await?;

    let order_id = order_res.last_insert_rowid();
    let effective_costs = crate::handlers::finance::resolve_effective_menu_costs_conn(&mut tx).await?;

    for item in &req.items {
        let menu = &menu_map[&item.menu_item_id];
        let subtotal = menu.price * item.quantity;
        let unit_cost_snapshot = effective_costs
            .get(&menu.id)
            .and_then(|c| c.cost_price);
        let item_note: String = item
            .item_note
            .as_deref()
            .unwrap_or("")
            .trim()
            .chars()
            .take(200)
            .collect();

        sqlx::query(
            r#"
            INSERT INTO order_items (
                order_id, menu_item_id, menu_name_snapshot, unit_price_snapshot, unit_cost_snapshot, quantity, subtotal, item_note
            )
            VALUES (?, ?, ?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(order_id)
        .bind(menu.id)
        .bind(&menu.name)
        .bind(menu.price)
        .bind(unit_cost_snapshot)
        .bind(item.quantity)
        .bind(subtotal)
        .bind(&item_note)
        .execute(&mut *tx)
        .await?;
    }

    for (&stock_id, &needed_qty) in &required_stock_totals {
        let stock = &stock_map[&stock_id];
        ensure_daily_stock_snapshot(&mut tx, &today, stock_id, stock.current_stock, &now).await?;

        let stock_after = stock
            .current_stock
            .checked_sub(needed_qty)
            .ok_or_else(|| AppError::InsufficientStock {
                menu_name: stock.name.clone(),
                available: stock.current_stock,
                requested: needed_qty,
            })?;
        let updated = sqlx::query(
            r#"
            UPDATE stock_items
            SET current_stock = current_stock - ?, updated_at = ?
            WHERE id = ? AND is_active = 1 AND current_stock >= ?
            "#,
        )
        .bind(needed_qty)
        .bind(&now)
        .bind(stock_id)
        .bind(needed_qty)
        .execute(&mut *tx)
        .await?;

        if updated.rows_affected() != 1 {
            return Err(AppError::InsufficientStock {
                menu_name: stock.name.clone(),
                available: stock.current_stock,
                requested: needed_qty,
            });
        }

        sqlx::query(
            r#"
            INSERT INTO order_stock_deductions (order_id, stock_item_id, stock_name_snapshot, quantity)
            VALUES (?, ?, ?, ?)
            "#,
        )
        .bind(order_id)
        .bind(stock_id)
        .bind(&stock.name)
        .bind(needed_qty)
        .execute(&mut *tx)
        .await?;

        sqlx::query(
            r#"
            UPDATE daily_stock_item_snapshots
            SET sold_qty = sold_qty + ?, updated_at = ?
            WHERE business_date = ? AND stock_item_id = ?
            "#,
        )
        .bind(needed_qty)
        .bind(&now)
        .bind(&today)
        .bind(stock_id)
        .execute(&mut *tx)
        .await?;

        sqlx::query(
            r#"
            INSERT INTO stock_item_movements (
                business_date, stock_item_id, order_id, movement_type, qty_delta, stock_after, note, created_at
            )
            VALUES (?, ?, ?, 'ORDER_DEDUCT', ?, ?, ?, ?)
            "#,
        )
        .bind(&today)
        .bind(stock_id)
        .bind(order_id)
        .bind(-needed_qty)
        .bind(stock_after)
        .bind(format!("Pesanan {order_number} ({})", channel.name))
        .bind(&now)
        .execute(&mut *tx)
        .await?;
    }

    let order_row: OrderRow = sqlx::query_as("SELECT * FROM orders WHERE id = ?")
        .bind(order_id)
        .fetch_one(&mut *tx)
        .await?;
    if order_row.status == "PAID" {
        let _ = crate::handlers::vouchers::auto_issue_voucher_for_paid_order_tx(
            &mut tx,
            &order_row,
            &auth.username,
            &now,
        )
        .await?;
    }
    let detail = crate::handlers::vouchers::load_order_detail_tx(&mut tx, order_id).await?;

    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(detail)))
}

fn sanitize_text(raw: &str, max_chars: usize) -> String {
    raw.chars()
        .filter(|c| !c.is_control() && !matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'))
        .collect::<String>()
        .trim()
        .chars()
        .take(max_chars)
        .collect()
}

pub async fn list_orders(
    auth: AuthUser,
    State(state): State<AppState>,
    Query(query): Query<OrderQuery>,
) -> AppResult<Json<Vec<OrderDetail>>> {
    auth.require_roles(&[Role::Cashier, Role::Owner, Role::Admin])?;
    let business_date = parse_business_date(query.date.as_deref())?;

    let status_filter = query
        .status
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("ALL"))
        .map(|s| s.to_uppercase());

    // Single read transaction ensures WAL snapshot consistency across orders, items, promos, vouchers, and edit logs
    let mut tx = state.pool.begin().await?;

    let (orders, all_items): (Vec<OrderRow>, Vec<OrderItemDetail>) =
        match (status_filter, query.channel_id) {
            (Some(status), Some(cid)) => {
                let o = sqlx::query_as(
                    "SELECT * FROM orders WHERE business_date = ? AND status = ? AND channel_id = ? ORDER BY id DESC",
                )
                .bind(&business_date)
                .bind(&status)
                .bind(cid)
                .fetch_all(&mut *tx)
                .await?;
                let i = sqlx::query_as(
                    r#"
                    SELECT oi.id, oi.order_id, oi.menu_item_id, oi.menu_name_snapshot, oi.unit_price_snapshot, oi.quantity, oi.subtotal, oi.item_note
                    FROM order_items oi
                    INNER JOIN orders o ON o.id = oi.order_id
                    WHERE o.business_date = ? AND o.status = ? AND o.channel_id = ?
                    ORDER BY oi.id ASC
                    "#,
                )
                .bind(&business_date)
                .bind(&status)
                .bind(cid)
                .fetch_all(&mut *tx)
                .await?;
                (o, i)
            }
            (Some(status), None) => {
                let o = sqlx::query_as(
                    "SELECT * FROM orders WHERE business_date = ? AND status = ? ORDER BY id DESC",
                )
                .bind(&business_date)
                .bind(&status)
                .fetch_all(&mut *tx)
                .await?;
                let i = sqlx::query_as(
                    r#"
                    SELECT oi.id, oi.order_id, oi.menu_item_id, oi.menu_name_snapshot, oi.unit_price_snapshot, oi.quantity, oi.subtotal, oi.item_note
                    FROM order_items oi
                    INNER JOIN orders o ON o.id = oi.order_id
                    WHERE o.business_date = ? AND o.status = ?
                    ORDER BY oi.id ASC
                    "#,
                )
                .bind(&business_date)
                .bind(&status)
                .fetch_all(&mut *tx)
                .await?;
                (o, i)
            }
            (None, Some(cid)) => {
                let o = sqlx::query_as(
                    "SELECT * FROM orders WHERE business_date = ? AND channel_id = ? ORDER BY id DESC",
                )
                .bind(&business_date)
                .bind(cid)
                .fetch_all(&mut *tx)
                .await?;
                let i = sqlx::query_as(
                    r#"
                    SELECT oi.id, oi.order_id, oi.menu_item_id, oi.menu_name_snapshot, oi.unit_price_snapshot, oi.quantity, oi.subtotal, oi.item_note
                    FROM order_items oi
                    INNER JOIN orders o ON o.id = oi.order_id
                    WHERE o.business_date = ? AND o.channel_id = ?
                    ORDER BY oi.id ASC
                    "#,
                )
                .bind(&business_date)
                .bind(cid)
                .fetch_all(&mut *tx)
                .await?;
                (o, i)
            }
            (None, None) => {
                let o = sqlx::query_as(
                    "SELECT * FROM orders WHERE business_date = ? ORDER BY id DESC",
                )
                .bind(&business_date)
                .fetch_all(&mut *tx)
                .await?;
                let i = sqlx::query_as(
                    r#"
                    SELECT oi.id, oi.order_id, oi.menu_item_id, oi.menu_name_snapshot, oi.unit_price_snapshot, oi.quantity, oi.subtotal, oi.item_note
                    FROM order_items oi
                    INNER JOIN orders o ON o.id = oi.order_id
                    WHERE o.business_date = ?
                    ORDER BY oi.id ASC
                    "#,
                )
                .bind(&business_date)
                .fetch_all(&mut *tx)
                .await?;
                (o, i)
            }
        };

    if orders.is_empty() {
        tx.commit().await?;
        return Ok(Json(Vec::new()));
    }

    let all_applied_promos: Vec<AppliedPromotionDetail> = sqlx::query_as(
        r#"
        SELECT ap.*
        FROM applied_promotions ap
        INNER JOIN orders o ON o.id = ap.order_id
        WHERE o.business_date = ? AND ap.status = 'APPLIED'
        ORDER BY ap.id ASC
        "#,
    )
    .bind(&business_date)
    .fetch_all(&mut *tx)
    .await?;

    let all_applied_vouchers: Vec<crate::models::AppliedVoucherDetail> = sqlx::query_as(
        r#"
        SELECT av.*
        FROM applied_vouchers av
        INNER JOIN orders o ON o.id = av.order_id
        WHERE o.business_date = ? AND av.status = 'APPLIED'
        ORDER BY av.id ASC
        "#,
    )
    .bind(&business_date)
    .fetch_all(&mut *tx)
    .await?;

    let all_issued_vouchers: Vec<crate::models::IssuedVoucherDetail> = sqlx::query_as(
        r#"
        SELECT iv.*
        FROM issued_vouchers iv
        INNER JOIN orders o ON o.id = iv.source_order_id
        WHERE o.business_date = ? AND iv.status != 'VOIDED'
        ORDER BY iv.id ASC
        "#,
    )
    .bind(&business_date)
    .fetch_all(&mut *tx)
    .await?;

    let all_edit_logs: Vec<OrderEditLog> = sqlx::query_as(
        r#"
        SELECT el.*
        FROM order_edit_logs el
        INNER JOIN orders o ON o.id = el.order_id
        WHERE o.business_date = ?
        ORDER BY el.id DESC
        "#,
    )
    .bind(&business_date)
    .fetch_all(&mut *tx)
    .await?;

    tx.commit().await?;

    let mut items_by_order: HashMap<i64, Vec<OrderItemDetail>> = HashMap::new();
    for item in all_items {
        items_by_order.entry(item.order_id).or_default().push(item);
    }

    let mut promos_by_order: HashMap<i64, Vec<AppliedPromotionDetail>> = HashMap::new();
    for ap in all_applied_promos {
        promos_by_order.entry(ap.order_id).or_default().push(ap);
    }

    let mut vouchers_by_order: HashMap<i64, Vec<crate::models::AppliedVoucherDetail>> =
        HashMap::new();
    for av in all_applied_vouchers {
        vouchers_by_order.entry(av.order_id).or_default().push(av);
    }

    let mut issued_by_order: HashMap<i64, Vec<crate::models::IssuedVoucherDetail>> = HashMap::new();
    for iv in all_issued_vouchers {
        if let Some(oid) = iv.source_order_id {
            issued_by_order.entry(oid).or_default().push(iv);
        }
    }

    let mut edit_logs_by_order: HashMap<i64, Vec<OrderEditLog>> = HashMap::new();
    for el in all_edit_logs {
        edit_logs_by_order.entry(el.order_id).or_default().push(el);
    }

    let details = orders
        .into_iter()
        .map(|o| {
            let items = items_by_order.remove(&o.id).unwrap_or_default();
            let promos = promos_by_order.remove(&o.id).unwrap_or_default();
            let vouchers = vouchers_by_order.remove(&o.id).unwrap_or_default();
            let issued = issued_by_order.remove(&o.id).unwrap_or_default();
            let edit_logs = edit_logs_by_order.remove(&o.id).unwrap_or_default();
            OrderDetail::from_parts(o, items, promos, vouchers, issued, edit_logs)
        })
        .collect();

    Ok(Json(details))
}

pub async fn get_order(
    auth: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> AppResult<Json<OrderDetail>> {
    auth.require_roles(&[Role::Cashier, Role::Owner, Role::Admin])?;
    let mut tx = state.pool.begin().await?;
    let exists: Option<(i64,)> = sqlx::query_as("SELECT id FROM orders WHERE id = ?")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
    if exists.is_none() {
        return Err(AppError::NotFound(format!("Nota #{id} tidak ditemukan")));
    }
    let detail = crate::handlers::vouchers::load_order_detail_tx(&mut tx, id).await?;
    tx.commit().await?;

    Ok(Json(detail))
}

pub async fn update_order(
    auth: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(req): Json<UpdateOrderRequest>,
) -> AppResult<Json<OrderDetail>> {
    auth.require_roles(&[Role::Cashier, Role::Owner, Role::Admin])?;

    if req.items.is_empty() {
        return Err(AppError::Validation(
            "Nota harus memiliki minimal 1 item makanan/minuman".into(),
        ));
    }
    if req.items.len() > MAX_ORDER_ITEMS {
        return Err(AppError::Validation(format!(
            "Jumlah baris item dalam satu nota maksimal {MAX_ORDER_ITEMS}"
        )));
    }

    let mut requested_menu_totals: HashMap<i64, i64> = HashMap::new();
    let mut normalized_items: Vec<(i64, i64, String)> = Vec::with_capacity(req.items.len());
    for item in &req.items {
        if item.quantity <= 0 || item.quantity > MAX_ITEM_QTY {
            return Err(AppError::Validation(format!(
                "Jumlah pesanan setiap item harus antara 1 hingga {MAX_ITEM_QTY}"
            )));
        }
        let entry = requested_menu_totals.entry(item.menu_item_id).or_insert(0);
        *entry = entry
            .checked_add(item.quantity)
            .ok_or_else(|| AppError::Validation("Total jumlah pesanan melebihi batas".into()))?;
        let clean_note = sanitize_text(item.item_note.as_deref().unwrap_or(""), 200);
        normalized_items.push((item.menu_item_id, item.quantity, clean_note));
    }

    let (today, now) = now_business_and_iso();
    let customer_label = sanitize_text(req.customer_label.as_deref().unwrap_or(""), 120);
    let notes = sanitize_text(req.notes.as_deref().unwrap_or(""), 500);
    let reason = sanitize_text(req.reason.as_deref().unwrap_or(""), 500);

    let mut tx = begin_write_tx(&state.pool).await?;

    let order: OrderRow = sqlx::query_as("SELECT * FROM orders WHERE id = ?")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("Nota #{id} tidak ditemukan")))?;

    let day_status = get_store_day_status_tx(&mut tx, &order.business_date).await?;
    if day_status == "CLOSED" {
        return Err(AppError::Conflict(
            "Toko untuk tanggal nota ini sudah ditutup. Nota tidak dapat diubah.".into(),
        ));
    }
    if day_status == "NOT_OPENED" {
        return Err(AppError::Conflict(
            "Toko belum dibuka untuk tanggal nota ini. Nota tidak dapat diubah.".into(),
        ));
    }

    match order.status.as_str() {
        "UNPAID" => {}
        "PAID" => {
            return Err(AppError::Conflict(
                "Nota yang sudah LUNAS tidak dapat diubah.".into(),
            ))
        }
        "VOIDED" => {
            return Err(AppError::Conflict(
                "Nota yang sudah dibatalkan tidak dapat diubah.".into(),
            ))
        }
        _ => return Err(AppError::Conflict("Status nota tidak valid".into())),
    }

    if let Some(expected) = req.expected_edit_version {
        if order.edit_version != expected {
            return Err(AppError::Conflict(
                "Nota ini baru saja diubah oleh pengguna lain. Muat ulang daftar nota terlebih dahulu."
                    .into(),
            ));
        }
    }

    let active_promo_count: (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM applied_promotions WHERE order_id = ? AND status = 'APPLIED'",
    )
    .bind(order.id)
    .fetch_one(&mut *tx)
    .await?;
    let active_voucher_count: (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM applied_vouchers WHERE order_id = ? AND status = 'APPLIED'",
    )
    .bind(order.id)
    .fetch_one(&mut *tx)
    .await?;
    if active_promo_count.0 > 0 || active_voucher_count.0 > 0 {
        return Err(AppError::Conflict(
            "Hapus promo atau voucher yang terpasang terlebih dahulu sebelum mengubah isi nota."
                .into(),
        ));
    }

    #[derive(Debug, sqlx::FromRow)]
    struct OrderItemWithCostRow {
        menu_item_id: i64,
        menu_name_snapshot: String,
        unit_price_snapshot: i64,
        unit_cost_snapshot: Option<i64>,
        quantity: i64,
        item_note: String,
    }

    let old_items: Vec<OrderItemWithCostRow> = sqlx::query_as(
        "SELECT menu_item_id, menu_name_snapshot, unit_price_snapshot, unit_cost_snapshot, quantity, item_note FROM order_items WHERE order_id = ? ORDER BY id ASC",
    )
    .bind(order.id)
    .fetch_all(&mut *tx)
    .await?;

    // Check no-op edit (identical metadata and items)
    let is_noop = order.customer_label == customer_label
        && order.notes == notes
        && old_items.len() == normalized_items.len()
        && old_items
            .iter()
            .zip(normalized_items.iter())
            .all(|(old, (mid, qty, note))| {
                old.menu_item_id == *mid && old.quantity == *qty && old.item_note == *note
            });
    if is_noop {
        let detail = crate::handlers::vouchers::load_order_detail_tx(&mut tx, order.id).await?;
        tx.commit().await?;
        return Ok(Json(detail));
    }

    let mut old_menu_totals: HashMap<i64, i64> = HashMap::new();
    let mut existing_snapshots: HashMap<i64, (String, i64, Option<i64>)> = HashMap::new();
    for item in &old_items {
        *old_menu_totals.entry(item.menu_item_id).or_insert(0) += item.quantity;
        existing_snapshots
            .entry(item.menu_item_id)
            .or_insert_with(|| {
                (
                    item.menu_name_snapshot.clone(),
                    item.unit_price_snapshot,
                    item.unit_cost_snapshot,
                )
            });
    }

    let old_deductions_rows: Vec<OrderStockDeductionRow> = sqlx::query_as(
        "SELECT stock_item_id, quantity FROM order_stock_deductions WHERE order_id = ?",
    )
    .bind(order.id)
    .fetch_all(&mut *tx)
    .await?;
    let mut old_deducted: HashMap<i64, i64> = HashMap::new();
    for row in old_deductions_rows {
        *old_deducted.entry(row.stock_item_id).or_insert(0) += row.quantity;
    }

    // Validate menus and compute new required stock totals
    let mut menu_map: HashMap<i64, MenuItemRow> = HashMap::new();
    let mut new_required: HashMap<i64, i64> = HashMap::new();
    for (&menu_id, &new_total_qty) in &requested_menu_totals {
        let menu: MenuItemRow = sqlx::query_as(
            "SELECT id, name, category, price, is_active, created_at, updated_at FROM menu_items WHERE id = ?",
        )
        .bind(menu_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("Menu dengan ID #{menu_id} tidak ditemukan")))?;

        let old_qty = old_menu_totals.get(&menu_id).copied().unwrap_or(0);
        if new_total_qty > old_qty && menu.is_active == 0 {
            return Err(AppError::Validation(format!(
                "Menu '{}' sedang tidak aktif",
                menu.name
            )));
        }

        let reqs: Vec<StockReqRow> = sqlx::query_as(
            "SELECT stock_item_id, qty_per_unit FROM menu_stock_requirements WHERE menu_item_id = ?",
        )
        .bind(menu_id)
        .fetch_all(&mut *tx)
        .await?;
        if reqs.is_empty() {
            return Err(AppError::Validation(format!(
                "Menu '{}' belum terhubung ke item stok manapun",
                menu.name
            )));
        }
        for r in reqs {
            let needed = r
                .qty_per_unit
                .checked_mul(new_total_qty)
                .ok_or_else(|| AppError::Validation("Jumlah stok terlalu besar".into()))?;
            let stock_total = new_required.entry(r.stock_item_id).or_insert(0);
            *stock_total = stock_total
                .checked_add(needed)
                .ok_or_else(|| AppError::Validation("Total kebutuhan stok terlalu besar".into()))?;
        }

        menu_map.insert(menu_id, menu);
    }

    // Only mutate live `stock_items.current_stock` when editing today's OPEN business day
    let is_live_today = order.business_date == today && day_status == "OPEN";

    let mut all_stock_ids: BTreeSet<i64> = BTreeSet::new();
    all_stock_ids.extend(old_deducted.keys().copied());
    all_stock_ids.extend(new_required.keys().copied());

    let mut stock_map: HashMap<i64, StockItem> = HashMap::new();
    for &stock_id in &all_stock_ids {
        let stock: StockItem = sqlx::query_as("SELECT * FROM stock_items WHERE id = ?")
            .bind(stock_id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(|| AppError::NotFound(format!("Item stok #{stock_id} tidak ditemukan")))?;

        let old_qty = old_deducted.get(&stock_id).copied().unwrap_or(0);
        let new_qty = new_required.get(&stock_id).copied().unwrap_or(0);
        let delta = new_qty - old_qty;

        if delta > 0 && is_live_today {
            if stock.is_active == 0 {
                return Err(AppError::Validation(format!(
                    "Item stok '{}' sedang tidak aktif",
                    stock.name
                )));
            }
            if stock.current_stock < delta {
                return Err(AppError::InsufficientStock {
                    menu_name: stock.name,
                    available: stock.current_stock,
                    requested: delta,
                });
            }
        }
        stock_map.insert(stock_id, stock);
    }

    // Apply net stock deltas atomically
    for &stock_id in &all_stock_ids {
        let stock = &stock_map[&stock_id];
        let old_qty = old_deducted.get(&stock_id).copied().unwrap_or(0);
        let new_qty = new_required.get(&stock_id).copied().unwrap_or(0);
        let delta = new_qty - old_qty;
        if delta == 0 {
            continue;
        }

        ensure_daily_stock_snapshot(
            &mut tx,
            &order.business_date,
            stock_id,
            stock.current_stock,
            &now,
        )
        .await?;

        if delta > 0 {
            let stock_after = if is_live_today {
                let next = stock
                    .current_stock
                    .checked_sub(delta)
                    .ok_or_else(|| AppError::InsufficientStock {
                        menu_name: stock.name.clone(),
                        available: stock.current_stock,
                        requested: delta,
                    })?;
                let updated = sqlx::query(
                    r#"
                    UPDATE stock_items
                    SET current_stock = current_stock - ?, updated_at = ?
                    WHERE id = ? AND is_active = 1 AND current_stock >= ?
                    "#,
                )
                .bind(delta)
                .bind(&now)
                .bind(stock_id)
                .bind(delta)
                .execute(&mut *tx)
                .await?;
                if updated.rows_affected() != 1 {
                    return Err(AppError::InsufficientStock {
                        menu_name: stock.name.clone(),
                        available: stock.current_stock,
                        requested: delta,
                    });
                }
                next
            } else {
                stock.current_stock
            };

            sqlx::query(
                r#"
                UPDATE daily_stock_item_snapshots
                SET sold_qty = sold_qty + ?, updated_at = ?
                WHERE business_date = ? AND stock_item_id = ?
                "#,
            )
            .bind(delta)
            .bind(&now)
            .bind(&order.business_date)
            .bind(stock_id)
            .execute(&mut *tx)
            .await?;

            sqlx::query(
                r#"
                INSERT INTO stock_item_movements (
                    business_date, stock_item_id, order_id, movement_type, qty_delta, stock_after, note, created_at
                )
                VALUES (?, ?, ?, 'ORDER_DEDUCT', ?, ?, ?, ?)
                "#,
            )
            .bind(&order.business_date)
            .bind(stock_id)
            .bind(order.id)
            .bind(-delta)
            .bind(stock_after)
            .bind(format!("Edit nota {} (+{delta})", order.order_number))
            .bind(&now)
            .execute(&mut *tx)
            .await?;
        } else {
            let restore_qty = -delta;
            let stock_after = if is_live_today {
                let next = stock
                    .current_stock
                    .checked_add(restore_qty)
                    .ok_or_else(|| AppError::Validation("Stok melebihi batas".into()))?;
                sqlx::query("UPDATE stock_items SET current_stock = ?, updated_at = ? WHERE id = ?")
                    .bind(next)
                    .bind(&now)
                    .bind(stock_id)
                    .execute(&mut *tx)
                    .await?;
                next
            } else {
                stock.current_stock
            };

            sqlx::query(
                r#"
                UPDATE daily_stock_item_snapshots
                SET sold_qty = MAX(0, sold_qty - ?), updated_at = ?
                WHERE business_date = ? AND stock_item_id = ?
                "#,
            )
            .bind(restore_qty)
            .bind(&now)
            .bind(&order.business_date)
            .bind(stock_id)
            .execute(&mut *tx)
            .await?;

            sqlx::query(
                r#"
                INSERT INTO stock_item_movements (
                    business_date, stock_item_id, order_id, movement_type, qty_delta, stock_after, note, created_at
                )
                VALUES (?, ?, ?, 'ORDER_DEDUCT', ?, ?, ?, ?)
                "#,
            )
            .bind(&order.business_date)
            .bind(stock_id)
            .bind(order.id)
            .bind(restore_qty)
            .bind(stock_after)
            .bind(format!("Edit nota {} (-{restore_qty})", order.order_number))
            .bind(&now)
            .execute(&mut *tx)
            .await?;
        }
    }

    // Replace order_stock_deductions with the new positive totals
    sqlx::query("DELETE FROM order_stock_deductions WHERE order_id = ?")
        .bind(order.id)
        .execute(&mut *tx)
        .await?;
    for &stock_id in &all_stock_ids {
        let new_qty = new_required.get(&stock_id).copied().unwrap_or(0);
        if new_qty > 0 {
            let stock = &stock_map[&stock_id];
            sqlx::query(
                r#"
                INSERT INTO order_stock_deductions (order_id, stock_item_id, stock_name_snapshot, quantity)
                VALUES (?, ?, ?, ?)
                "#,
            )
            .bind(order.id)
            .bind(stock_id)
            .bind(&stock.name)
            .bind(new_qty)
            .execute(&mut *tx)
            .await?;
        }
    }

    // Replace order_items, preserving original price & cost snapshot for existing menu_item_ids
    let effective_costs = crate::handlers::finance::resolve_effective_menu_costs_conn(&mut tx).await?;
    let mut new_subtotal: i64 = 0;
    type NewOrderItemRow = (i64, String, i64, Option<i64>, i64, i64, String);
    let mut new_item_rows: Vec<NewOrderItemRow> =
        Vec::with_capacity(normalized_items.len());
    for (menu_id, qty, item_note) in &normalized_items {
        let resolved_cost = effective_costs.get(menu_id).and_then(|c| c.cost_price);
        let (name_snap, price_snap, cost_snap) =
            if let Some((n, p, c)) = existing_snapshots.get(menu_id) {
                (n.clone(), *p, c.or(resolved_cost))
            } else {
                let m = &menu_map[menu_id];
                (m.name.clone(), m.price, resolved_cost)
            };
        let line_subtotal = price_snap
            .checked_mul(*qty)
            .ok_or_else(|| AppError::Validation("Total harga melebihi batas".into()))?;
        new_subtotal = new_subtotal
            .checked_add(line_subtotal)
            .ok_or_else(|| AppError::Validation("Total nota melebihi batas".into()))?;
        new_item_rows.push((
            *menu_id,
            name_snap,
            price_snap,
            cost_snap,
            *qty,
            line_subtotal,
            item_note.clone(),
        ));
    }

    sqlx::query("DELETE FROM order_items WHERE order_id = ?")
        .bind(order.id)
        .execute(&mut *tx)
        .await?;
    for (menu_id, name_snap, price_snap, cost_snap, qty, line_subtotal, item_note) in &new_item_rows
    {
        sqlx::query(
            r#"
            INSERT INTO order_items (
                order_id, menu_item_id, menu_name_snapshot, unit_price_snapshot, unit_cost_snapshot, quantity, subtotal, item_note
            )
            VALUES (?, ?, ?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(order.id)
        .bind(menu_id)
        .bind(name_snap)
        .bind(price_snap)
        .bind(cost_snap)
        .bind(qty)
        .bind(line_subtotal)
        .bind(item_note)
        .execute(&mut *tx)
        .await?;
    }

    // Build compact human-readable diff summary
    let mut diff_parts: Vec<String> = Vec::new();
    let mut all_menu_ids: BTreeSet<i64> = BTreeSet::new();
    all_menu_ids.extend(old_menu_totals.keys().copied());
    all_menu_ids.extend(requested_menu_totals.keys().copied());
    for mid in all_menu_ids {
        let old_q = old_menu_totals.get(&mid).copied().unwrap_or(0);
        let new_q = requested_menu_totals.get(&mid).copied().unwrap_or(0);
        if old_q == new_q {
            continue;
        }
        let name = existing_snapshots
            .get(&mid)
            .map(|(n, _, _)| n.as_str())
            .or_else(|| menu_map.get(&mid).map(|m| m.name.as_str()))
            .unwrap_or("Menu");
        if old_q == 0 {
            diff_parts.push(format!("+{new_q} {name}"));
        } else if new_q == 0 {
            diff_parts.push(format!("-{old_q} {name}"));
        } else {
            diff_parts.push(format!("{name}: {old_q}→{new_q}"));
        }
    }
    if order.customer_label != customer_label {
        diff_parts.push("Pelanggan diubah".to_string());
    }
    if order.notes != notes {
        diff_parts.push("Catatan diubah".to_string());
    }
    if diff_parts.is_empty() {
        diff_parts.push("Catatan item diubah".to_string());
    }
    let diff_summary: String = diff_parts.join(", ").chars().take(1000).collect();

    let updated = sqlx::query(
        r#"
        UPDATE orders
        SET customer_label = ?, notes = ?, subtotal_amount = ?, discount_amount = 0, total_amount = ?,
            edit_version = edit_version + 1, updated_at = ?
        WHERE id = ? AND status = 'UNPAID' AND edit_version = ?
        "#,
    )
    .bind(&customer_label)
    .bind(&notes)
    .bind(new_subtotal)
    .bind(new_subtotal)
    .bind(&now)
    .bind(order.id)
    .bind(order.edit_version)
    .execute(&mut *tx)
    .await?;

    if updated.rows_affected() != 1 {
        return Err(AppError::Conflict(
            "Nota ini baru saja diubah atau dibayar oleh pengguna lain. Muat ulang daftar nota."
                .into(),
        ));
    }

    sqlx::query(
        r#"
        INSERT INTO order_edit_logs (
            order_id, edit_version, edited_by_user_id, edited_by_username,
            reason, before_subtotal, after_subtotal, before_total, after_total,
            diff_summary, created_at
        )
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
        "#,
    )
    .bind(order.id)
    .bind(order.edit_version + 1)
    .bind(auth.id)
    .bind(&auth.username)
    .bind(&reason)
    .bind(order.subtotal_amount)
    .bind(new_subtotal)
    .bind(order.total_amount)
    .bind(new_subtotal)
    .bind(&diff_summary)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    let detail = crate::handlers::vouchers::load_order_detail_tx(&mut tx, order.id).await?;
    tx.commit().await?;

    tracing::info!(
        actor = %auth.username,
        order_id = order.id,
        order_number = %order.order_number,
        edit_version = detail.edit_version,
        diff = %diff_summary,
        "unpaid order updated"
    );

    Ok(Json(detail))
}

const MAX_CASH_RECEIVED: i64 = 1_000_000_000;

pub async fn pay_order(
    auth: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<i64>,
    body: Bytes,
) -> AppResult<Json<OrderDetail>> {
    auth.require_roles(&[Role::Cashier, Role::Owner, Role::Admin])?;
    let req = if body.iter().all(|b| b.is_ascii_whitespace()) {
        PayOrderRequest {
            expected_edit_version: None,
            payment_method: None,
            cash_received: None,
        }
    } else {
        serde_json::from_slice(&body)
            .map_err(|_| AppError::Validation("Payload pembayaran tidak valid".into()))?
    };

    let explicit_method = req
        .payment_method
        .as_deref()
        .map(|s| s.trim().to_ascii_uppercase());
    let payment_method: &'static str = match explicit_method.as_deref() {
        None | Some("") | Some("CASH") => "CASH",
        Some("QRIS") => "QRIS",
        Some(_) => {
            return Err(AppError::Validation(
                "Metode pembayaran harus CASH atau QRIS".into(),
            ));
        }
    };

    if payment_method == "QRIS" && req.cash_received.is_some() {
        return Err(AppError::Validation(
            "Pembayaran QRIS tidak menerima nominal uang tunai".into(),
        ));
    }

    let (_today, now) = now_business_and_iso();
    let mut tx = begin_write_tx(&state.pool).await?;

    let order: Option<OrderRow> = sqlx::query_as("SELECT * FROM orders WHERE id = ?")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;

    let order = order.ok_or_else(|| AppError::NotFound(format!("Nota #{id} tidak ditemukan")))?;

    let day_status = get_store_day_status_tx(&mut tx, &order.business_date).await?;
    if day_status == "CLOSED" {
        return Err(AppError::Conflict(
            "Toko untuk tanggal nota ini sudah ditutup.".into(),
        ));
    }

    match order.status.as_str() {
        "UNPAID" => {}
        "PAID" => return Err(AppError::Conflict("Nota ini sudah dibayar (LUNAS)".into())),
        "VOIDED" => {
            return Err(AppError::Conflict(
                "Nota yang sudah dibatalkan tidak dapat dibayar".into(),
            ))
        }
        _ => return Err(AppError::Conflict("Status nota tidak valid".into())),
    }

    if let Some(expected) = req.expected_edit_version {
        if order.edit_version != expected {
            return Err(AppError::Conflict(
                "Nota ini baru saja diubah oleh pengguna lain. Muat ulang untuk melihat total terbaru sebelum membayar."
                    .into(),
            ));
        }
    }

    let (min_cash, min_qris) = crate::handlers::admin::get_payment_settings_tx(&mut tx).await?;
    let has_discount = order.discount_amount > 0;
    let total_fmt = format_rupiah_id(order.total_amount);
    match payment_method {
        "CASH" if order.total_amount < min_cash => {
            let min_fmt = format_rupiah_id(min_cash);
            let qris_ok = order.total_amount >= min_qris;
            let msg = match (qris_ok, has_discount) {
                (true, true) => format!("Total tagihan Rp {total_fmt} kurang dari minimal bayar Tunai (Rp {min_fmt}). Pilih QRIS atau hapus promo/voucher dulu."),
                (true, false) => format!("Total tagihan Rp {total_fmt} kurang dari minimal bayar Tunai (Rp {min_fmt}). Pilih QRIS."),
                (false, true) => format!("Total tagihan Rp {total_fmt} kurang dari minimal bayar Tunai (Rp {min_fmt}). Hapus promo/voucher dulu."),
                (false, false) => format!("Total tagihan Rp {total_fmt} kurang dari minimal bayar Tunai (Rp {min_fmt})."),
            };
            return Err(AppError::Validation(msg));
        }
        "QRIS" if order.total_amount < min_qris => {
            let min_fmt = format_rupiah_id(min_qris);
            let cash_ok = order.total_amount >= min_cash;
            let msg = match (cash_ok, has_discount) {
                (true, true) => format!("Total tagihan Rp {total_fmt} kurang dari minimal bayar QRIS (Rp {min_fmt}). Pilih Tunai atau hapus promo/voucher dulu."),
                (true, false) => format!("Total tagihan Rp {total_fmt} kurang dari minimal bayar QRIS (Rp {min_fmt}). Pilih Tunai."),
                (false, true) => format!("Total tagihan Rp {total_fmt} kurang dari minimal bayar QRIS (Rp {min_fmt}). Hapus promo/voucher dulu."),
                (false, false) => format!("Total tagihan Rp {total_fmt} kurang dari minimal bayar QRIS (Rp {min_fmt})."),
            };
            return Err(AppError::Validation(msg));
        }
        _ => {}
    }

    let (cash_received, change_amount): (Option<i64>, Option<i64>) = match payment_method {
        "CASH" => {
            let tendered = match req.cash_received {
                Some(v) => v,
                None if explicit_method.as_deref() == Some("CASH") => {
                    return Err(AppError::Validation(
                        "Masukkan nominal uang tunai yang diterima".into(),
                    ));
                }
                // Backward-compatible empty/legacy payload defaults to exact cash
                None => order.total_amount,
            };
            if !(0..=MAX_CASH_RECEIVED).contains(&tendered) {
                return Err(AppError::Validation(
                    "Nominal uang tunai tidak valid".into(),
                ));
            }
            if tendered < order.total_amount {
                return Err(AppError::Validation(format!(
                    "Uang tunai (Rp {}) kurang dari total tagihan (Rp {})",
                    tendered, order.total_amount
                )));
            }
            let change = tendered
                .checked_sub(order.total_amount)
                .ok_or_else(|| AppError::Validation("Perhitungan kembalian tidak valid".into()))?;
            (Some(tendered), Some(change))
        }
        "QRIS" => (None, None),
        _ => unreachable!(),
    };

    let paid_res = sqlx::query(
        "UPDATE orders SET status = 'PAID', paid_at = ?, payment_method = ?, cash_received = ?, change_amount = ? WHERE id = ? AND status = 'UNPAID' AND edit_version = ?",
    )
    .bind(&now)
    .bind(payment_method)
    .bind(cash_received)
    .bind(change_amount)
    .bind(id)
    .bind(order.edit_version)
    .execute(&mut *tx)
    .await?;

    if paid_res.rows_affected() != 1 {
        return Err(AppError::Conflict(
            "Nota ini baru saja berubah status atau diubah oleh pengguna lain. Muat ulang daftar nota."
                .into(),
        ));
    }

    let updated_row: OrderRow = sqlx::query_as("SELECT * FROM orders WHERE id = ?")
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
    let _ = crate::handlers::vouchers::auto_issue_voucher_for_paid_order_tx(
        &mut tx,
        &updated_row,
        &auth.username,
        &now,
    )
    .await?;
    let detail = crate::handlers::vouchers::load_order_detail_tx(&mut tx, id).await?;

    tx.commit().await?;
    Ok(Json(detail))
}

pub async fn apply_order_promo(
    auth: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(req): Json<ApplyOrderPromoRequest>,
) -> AppResult<Json<OrderDetail>> {
    auth.require_roles(&[Role::Cashier, Role::Owner, Role::Admin])?;
    let (_today, now) = now_business_and_iso();
    let (now_dt, now_dow, now_hhmm) = crate::db::now_local_schedule_clock();
    let mut tx = begin_write_tx(&state.pool).await?;

    let order: OrderRow = sqlx::query_as("SELECT * FROM orders WHERE id = ?")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("Nota #{id} tidak ditemukan")))?;

    let day_status = get_store_day_status_tx(&mut tx, &order.business_date).await?;
    if day_status == "CLOSED" {
        return Err(AppError::Conflict(
            "Toko untuk tanggal nota ini sudah ditutup.".into(),
        ));
    }
    if order.status != "UNPAID" {
        return Err(AppError::Conflict(
            "Promo hanya dapat diterapkan pada nota yang BELUM BAYAR.".into(),
        ));
    }

    // Release any previously applied promo on this UNPAID order first (so switching or re-applying is atomic)
    let prev_promos: Vec<(i64,)> = sqlx::query_as(
        "SELECT promo_id FROM applied_promotions WHERE order_id = ? AND status = 'APPLIED'",
    )
    .bind(order.id)
    .fetch_all(&mut *tx)
    .await?;
    if !prev_promos.is_empty() {
        sqlx::query(
            "UPDATE applied_promotions SET status = 'VOIDED' WHERE order_id = ? AND status = 'APPLIED'",
        )
        .bind(order.id)
        .execute(&mut *tx)
        .await?;
        for (old_pid,) in prev_promos {
            sqlx::query(
                "UPDATE promotions SET used_count = MAX(0, used_count - 1), updated_at = ? WHERE id = ?",
            )
            .bind(&now)
            .bind(old_pid)
            .execute(&mut *tx)
            .await?;
        }
    }

    let promo: PromotionRow = sqlx::query_as("SELECT * FROM promotions WHERE id = ?")
        .bind(req.promo_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("Promo #{} tidak ditemukan", req.promo_id)))?;

    if promo.is_active == 0 {
        return Err(AppError::Conflict("Promo ini sudah tidak aktif.".into()));
    }

    if let Some(ref start) = promo.start_at {
        if now_dt.as_str() < start.as_str() {
            return Err(AppError::Conflict(format!(
                "Promo ini baru berlaku mulai {}.",
                start.replace('T', " ")
            )));
        }
    }
    if let Some(ref end) = promo.end_at {
        if now_dt.as_str() > end.as_str() {
            return Err(AppError::Conflict(format!(
                "Promo ini sudah berakhir pada {}.",
                end.replace('T', " ")
            )));
        }
    }

    let schedules: Vec<crate::models::PromotionSchedule> = sqlx::query_as(
        "SELECT * FROM promotion_schedules WHERE promo_id = ? ORDER BY day_of_week ASC, start_time ASC",
    )
    .bind(promo.id)
    .fetch_all(&mut *tx)
    .await?;

    if !schedules.is_empty() {
        let in_schedule = schedules.iter().any(|s| {
            s.day_of_week == now_dow
                && now_hhmm.as_str() >= s.start_time.as_str()
                && now_hhmm.as_str() <= s.end_time.as_str()
        });
        if !in_schedule {
            return Err(AppError::Conflict(format!(
                "Promo ini tidak berlaku pada hari/jam sekarang ({now_hhmm})."
            )));
        }
    }

    if promo.regular_only != 0 {
        let is_regular = if let Some(cid) = order.channel_id {
            let code: Option<(String,)> =
                sqlx::query_as("SELECT code FROM sales_channels WHERE id = ?")
                    .bind(cid)
                    .fetch_optional(&mut *tx)
                    .await?;
            code.map(|(c,)| c.eq_ignore_ascii_case("regular"))
                .unwrap_or(false)
        } else {
            order.channel_name_snapshot.eq_ignore_ascii_case("regular")
        };
        if !is_regular {
            return Err(AppError::Conflict(
                "Promo ini hanya berlaku untuk saluran Regular (makan di tempat / bungkus)."
                    .into(),
            ));
        }
    }

    if order.subtotal_amount < promo.min_order_amount {
        return Err(AppError::Validation(format!(
            "Minimal belanja untuk promo ini adalah Rp{}.",
            promo.min_order_amount
        )));
    }

    let raw_discount = crate::handlers::vouchers::compute_raw_discount(
        order.subtotal_amount,
        &promo.discount_type,
        promo.discount_value,
        promo.max_discount,
    );
    let (existing_voucher_discount,): (i64,) = sqlx::query_as(
        "SELECT COALESCE(SUM(discount_amount), 0) FROM applied_vouchers WHERE order_id = ? AND status = 'APPLIED'",
    )
    .bind(order.id)
    .fetch_one(&mut *tx)
    .await?;
    let (min_cash, min_qris) = crate::handlers::admin::get_payment_settings_tx(&mut tx).await?;
    let min_payable = min_cash.min(min_qris).max(1);
    let combined_discount = existing_voucher_discount.saturating_add(raw_discount);
    if order.subtotal_amount.saturating_sub(combined_discount) < min_payable {
        return Err(AppError::Validation(
            crate::handlers::vouchers::DISCOUNT_LIMIT_EXCEEDED_MSG.into(),
        ));
    }
    let discount_amount = raw_discount;

    // O(1) atomic quota claim — no SELECT COUNT(*) scan inside write lock
    let claim_res = sqlx::query(
        "UPDATE promotions SET used_count = used_count + 1, updated_at = ? WHERE id = ? AND is_active = 1 AND used_count < quota_limit",
    )
    .bind(&now)
    .bind(promo.id)
    .execute(&mut *tx)
    .await?;

    if claim_res.rows_affected() == 0 {
        return Err(AppError::Conflict(format!(
            "Kuota promo \"{}\" sudah habis ({}/{}).",
            promo.name, promo.used_count, promo.quota_limit
        )));
    }

    sqlx::query(
        r#"
        INSERT INTO applied_promotions (
            order_id, promo_id, promo_name_snapshot, discount_amount,
            applied_by_username, status, created_at
        )
        VALUES (?, ?, ?, ?, ?, 'APPLIED', ?)
        "#,
    )
    .bind(order.id)
    .bind(promo.id)
    .bind(&promo.name)
    .bind(discount_amount)
    .bind(&auth.username)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    crate::handlers::vouchers::recalculate_order_totals_tx(&mut tx, order.id, order.subtotal_amount)
        .await?;
    let detail = crate::handlers::vouchers::load_order_detail_tx(&mut tx, order.id).await?;

    tx.commit().await?;
    tracing::info!(
        actor = %auth.username,
        order_id = order.id,
        promo_id = promo.id,
        discount_amount,
        "promo applied to order"
    );
    Ok(Json(detail))
}

pub async fn remove_order_promo(
    auth: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> AppResult<Json<OrderDetail>> {
    auth.require_roles(&[Role::Cashier, Role::Owner, Role::Admin])?;
    let (_today, now) = now_business_and_iso();
    let mut tx = begin_write_tx(&state.pool).await?;

    let order: OrderRow = sqlx::query_as("SELECT * FROM orders WHERE id = ?")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("Nota #{id} tidak ditemukan")))?;

    let day_status = get_store_day_status_tx(&mut tx, &order.business_date).await?;
    if day_status == "CLOSED" {
        return Err(AppError::Conflict(
            "Toko untuk tanggal nota ini sudah ditutup.".into(),
        ));
    }
    if order.status != "UNPAID" {
        return Err(AppError::Conflict(
            "Promo hanya dapat dihapus pada nota yang BELUM BAYAR.".into(),
        ));
    }

    let prev_promos: Vec<(i64,)> = sqlx::query_as(
        "SELECT promo_id FROM applied_promotions WHERE order_id = ? AND status = 'APPLIED'",
    )
    .bind(order.id)
    .fetch_all(&mut *tx)
    .await?;

    sqlx::query(
        "UPDATE applied_promotions SET status = 'VOIDED' WHERE order_id = ? AND status = 'APPLIED'",
    )
    .bind(order.id)
    .execute(&mut *tx)
    .await?;

    for (old_pid,) in prev_promos {
        sqlx::query(
            "UPDATE promotions SET used_count = MAX(0, used_count - 1), updated_at = ? WHERE id = ?",
        )
        .bind(&now)
        .bind(old_pid)
        .execute(&mut *tx)
        .await?;
    }

    crate::handlers::vouchers::recalculate_order_totals_tx(&mut tx, order.id, order.subtotal_amount)
        .await?;
    let detail = crate::handlers::vouchers::load_order_detail_tx(&mut tx, order.id).await?;

    tx.commit().await?;
    tracing::info!(actor = %auth.username, order_id = order.id, "promo removed from order");
    Ok(Json(detail))
}

pub async fn void_order(
    auth: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<i64>,
    payload: Option<Json<VoidOrderRequest>>,
) -> AppResult<Json<OrderDetail>> {
    auth.require_roles(&[Role::Cashier, Role::Owner, Role::Admin])?;
    let reason: String = payload
        .and_then(|Json(body)| body.reason)
        .map(|s| s.trim().chars().take(500).collect::<String>())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("Dibatalkan oleh {}", auth.username));

    let (today, now) = now_business_and_iso();
    let mut tx = begin_write_tx(&state.pool).await?;

    let order: Option<OrderRow> = sqlx::query_as("SELECT * FROM orders WHERE id = ?")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;

    let order = order.ok_or_else(|| AppError::NotFound(format!("Nota #{id} tidak ditemukan")))?;

    let day_status = get_store_day_status_tx(&mut tx, &order.business_date).await?;
    if day_status == "CLOSED" {
        return Err(AppError::Conflict(
            "Toko untuk tanggal nota ini sudah ditutup. Nota tidak dapat dibatalkan.".into(),
        ));
    }

    match order.status.as_str() {
        "UNPAID" => {}
        "PAID" => {
            if !matches!(auth.role, Role::Owner | Role::Admin) {
                return Err(AppError::Forbidden(
                    "Hanya Pemilik atau Administrator yang dapat membatalkan nota yang sudah LUNAS"
                        .into(),
                ));
            }
        }
        "VOIDED" => {
            return Err(AppError::Conflict(
                "Nota ini sudah dibatalkan sebelumnya".into(),
            ))
        }
        _ => return Err(AppError::Conflict("Status nota tidak valid".into())),
    }

    let _ = reason;
    // Only restore into live `stock_items.current_stock` if the order belongs to today AND today is OPEN
    // (prevents cross-day voiding from ever corrupting today's live inventory)
    let is_live_today = order.business_date == today && day_status == "OPEN";

    let deductions: Vec<OrderStockDeductionRow> = sqlx::query_as(
        "SELECT stock_item_id, quantity FROM order_stock_deductions WHERE order_id = ?",
    )
    .bind(id)
    .fetch_all(&mut *tx)
    .await?;

    for ded in deductions {
        let (current_stock,): (i64,) =
            sqlx::query_as("SELECT current_stock FROM stock_items WHERE id = ?")
                .bind(ded.stock_item_id)
                .fetch_one(&mut *tx)
                .await?;

        let stock_after = if is_live_today {
            let next = current_stock
                .checked_add(ded.quantity)
                .ok_or_else(|| AppError::Validation("Stok melebihi batas".into()))?;
            sqlx::query("UPDATE stock_items SET current_stock = ?, updated_at = ? WHERE id = ?")
                .bind(next)
                .bind(&now)
                .bind(ded.stock_item_id)
                .execute(&mut *tx)
                .await?;
            next
        } else {
            current_stock
        };

        ensure_daily_stock_snapshot(
            &mut tx,
            &order.business_date,
            ded.stock_item_id,
            current_stock,
            &now,
        )
        .await?;

        sqlx::query(
            r#"
            UPDATE daily_stock_item_snapshots
            SET sold_qty = MAX(0, sold_qty - ?),
                voided_qty = voided_qty + ?,
                updated_at = ?
            WHERE business_date = ? AND stock_item_id = ?
            "#,
        )
        .bind(ded.quantity)
        .bind(ded.quantity)
        .bind(&now)
        .bind(&order.business_date)
        .bind(ded.stock_item_id)
        .execute(&mut *tx)
        .await?;

        sqlx::query(
            r#"
            INSERT INTO stock_item_movements (
                business_date, stock_item_id, order_id, movement_type, qty_delta, stock_after, note, created_at
            )
            VALUES (?, ?, ?, 'ORDER_VOID_RESTORE', ?, ?, ?, ?)
            "#,
        )
        .bind(&order.business_date)
        .bind(ded.stock_item_id)
        .bind(order.id)
        .bind(ded.quantity)
        .bind(stock_after)
        .bind(format!("Pembatalan {}: {}", order.order_number, reason))
        .bind(&now)
        .execute(&mut *tx)
        .await?;
    }

    // Void any applied promotions on this order and restore their quota slots atomically
    let voided_promos: Vec<(i64,)> = sqlx::query_as(
        "SELECT promo_id FROM applied_promotions WHERE order_id = ? AND status = 'APPLIED'",
    )
    .bind(id)
    .fetch_all(&mut *tx)
    .await?;
    if !voided_promos.is_empty() {
        sqlx::query(
            "UPDATE applied_promotions SET status = 'VOIDED' WHERE order_id = ? AND status = 'APPLIED'",
        )
        .bind(id)
        .execute(&mut *tx)
        .await?;
        for (pid,) in voided_promos {
            sqlx::query(
                "UPDATE promotions SET used_count = MAX(0, used_count - 1), updated_at = ? WHERE id = ?",
            )
            .bind(&now)
            .bind(pid)
            .execute(&mut *tx)
            .await?;
        }
    }

    sqlx::query(
        "UPDATE orders SET status = 'VOIDED', voided_at = ?, void_reason = ? WHERE id = ?",
    )
    .bind(&now)
    .bind(&reason)
    .bind(id)
    .execute(&mut *tx)
    .await?;

    crate::handlers::vouchers::void_order_vouchers_tx(&mut tx, id, &now).await?;
    let detail = crate::handlers::vouchers::load_order_detail_tx(&mut tx, id).await?;

    tx.commit().await?;
    Ok(Json(detail))
}
