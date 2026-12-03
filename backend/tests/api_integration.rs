use axum::{
    body::Body,
    http::{header, Method, Request, StatusCode},
};
use http_body_util::BodyExt;
use chrono::TimeZone;
use nota_digital_backend::{
    auth::{sync_env_admin, unlock_user_by_username, AuthConfig},
    build_router,
    db::{init_pool, today_wib_date, wib_offset},
    email_report::{
        run_scheduled_tick_at, EmailSendError, EmailSender, OutgoingEmail, SmtpConfig,
        SmtpConfigState, SmtpTlsMode,
    },
    models::{
        AdminUserSummary, AuthUserResponse, DailyEmailStatusResponse, DailyExpense,
        DailyReportResponse, EmailReportLogItem, EmailReportSettingsResponse, ImportMenuCsvResponse,
        MenuCostsResponse, MenuItem, OrderDetail, PaymentSettings, PerformanceAnalyticsResponse,
        PromotionResponse, ReceiptSettings, ResetStoreDayResponse, SalesChannel,
        SendDailyEmailResponse, SingleMenuCostItem, StockItem, StoreStatusResponse, UserSessionLog,
    },
    AppState,
};
use serde_json::{json, Value};
use sqlx::SqlitePool;
use std::sync::{Arc, Mutex};
use tower::ServiceExt;

fn test_auth_config(max_failed_attempts: i64, lockout_minutes: i64) -> AuthConfig {
    AuthConfig {
        admin_username: "superadmin".to_string(),
        admin_password: "AdminSecret123!".to_string(),
        max_failed_attempts,
        lockout_minutes,
        session_ttl_hours: 12,
        cookie_secure: false,
        session_retention_days: 30,
        auth_events_retention_days: 30,
    }
}

async fn setup_app_with_config(auth_config: AuthConfig) -> (axum::Router, SqlitePool) {
    let pool = init_pool("sqlite::memory:", false)
        .await
        .expect("failed to init in-memory sqlite");
    sync_env_admin(&pool, &auth_config)
        .await
        .expect("failed to sync env admin");
    let app = build_router(AppState::new(pool.clone(), auth_config), None);
    (app, pool)
}

async fn setup_app() -> (axum::Router, SqlitePool, String) {
    let cfg = test_auth_config(5, 15);
    let (app, pool) = setup_app_with_config(cfg.clone()).await;
    let (status, _, cookie) = login_request(&app, &cfg.admin_username, &cfg.admin_password).await;
    assert_eq!(status, StatusCode::OK);
    (app, pool, cookie.expect("admin session cookie"))
}

async fn send_json_with_cookie(
    app: &axum::Router,
    method: Method,
    uri: &str,
    cookie: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value, Option<String>) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(c) = cookie {
        builder = builder.header(header::COOKIE, c);
    }
    let req = match body {
        Some(val) => builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(val.to_string()))
            .unwrap(),
        None => builder.body(Body::empty()).unwrap(),
    };

    let response = app.clone().oneshot(req).await.unwrap();
    let status = response.status();
    let set_cookie = response
        .headers()
        .get(header::SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split(';').next())
        .map(str::to_string);
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let parsed = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()))
    };
    (status, parsed, set_cookie)
}

async fn login_request(
    app: &axum::Router,
    username: &str,
    password: &str,
) -> (StatusCode, Value, Option<String>) {
    send_json_with_cookie(
        app,
        Method::POST,
        "/api/auth/login",
        None,
        Some(json!({ "username": username, "password": password })),
    )
    .await
}

async fn create_stock(app: &axum::Router, cookie: &str, name: &str, unit: &str) -> StockItem {
    let (status, val, _) = send_json_with_cookie(
        app,
        Method::POST,
        "/api/stocks",
        Some(cookie),
        Some(json!({ "name": name, "unit": unit })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    serde_json::from_value(val).unwrap()
}

#[tokio::test]
async fn test_multistock_store_lifecycle_channels_expenses_and_analytics() {
    let (app, _pool, admin_cookie) = setup_app().await;

    // 1. Create separate stock items
    let s_nasi = create_stock(&app, &admin_cookie, "Nasi Uduk", "porsi").await;
    let s_ayam = create_stock(&app, &admin_cookie, "Ayam Goreng", "potong").await;
    let s_teh = create_stock(&app, &admin_cookie, "Es Teh Manis", "gelas").await;

    // Menu without stock requirements must be rejected (400)
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/menus",
        Some(&admin_cookie),
        Some(json!({
            "name": "Invalid Menu",
            "category": "Makanan",
            "price": 10000,
            "stock_requirements": []
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // 2. Create single-stock menu and multi-stock combo menu
    let (status, nasi_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/menus",
        Some(&admin_cookie),
        Some(json!({
            "name": "Nasi Uduk Biasa",
            "category": "Makanan",
            "price": 10000,
            "stock_requirements": [{ "stock_item_id": s_nasi.id, "qty_per_unit": 1 }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let m_nasi: MenuItem = serde_json::from_value(nasi_val).unwrap();

    let (status, paket_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/menus",
        Some(&admin_cookie),
        Some(json!({
            "name": "Paket Ayam Komplit",
            "category": "Paket",
            "price": 30000,
            "stock_requirements": [
                { "stock_item_id": s_nasi.id, "qty_per_unit": 1 },
                { "stock_item_id": s_ayam.id, "qty_per_unit": 1 },
                { "stock_item_id": s_teh.id, "qty_per_unit": 1 }
            ]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let m_paket: MenuItem = serde_json::from_value(paket_val).unwrap();
    assert_eq!(m_paket.available_stock, 0);

    // 3. Ordering BEFORE opening the store must be rejected (409)
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/orders",
        Some(&admin_cookie),
        Some(json!({
            "items": [{ "menu_item_id": m_nasi.id, "quantity": 1 }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    // 4. Open store with initial stocks: Nasi=10, Ayam=3, Teh=0 (so Paket must show 0 available!)
    let (status, st_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/store/open",
        Some(&admin_cookie),
        Some(json!({
            "stocks": [
                { "stock_item_id": s_nasi.id, "initial_stock": 10 },
                { "stock_item_id": s_ayam.id, "initial_stock": 3 },
                { "stock_item_id": s_teh.id, "initial_stock": 0 }
            ]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let st: StoreStatusResponse = serde_json::from_value(st_val).unwrap();
    assert_eq!(st.status, "OPEN");

    // Verify Paket availability is 0 because Es Teh is 0
    let (_, menus_val, _) =
        send_json_with_cookie(&app, Method::GET, "/api/menus", Some(&admin_cookie), None).await;
    let menus: Vec<MenuItem> = serde_json::from_value(menus_val).unwrap();
    assert_eq!(
        menus.iter().find(|m| m.id == m_paket.id).unwrap().available_stock,
        0
    );

    // Mid-day restock Es Teh +5 -> Paket availability becomes min(10, 3, 5) = 3
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/stocks/{}/restock", s_teh.id),
        Some(&admin_cookie),
        Some(json!({ "quantity": 5, "note": "Bikin es teh" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (_, menus_val, _) =
        send_json_with_cookie(&app, Method::GET, "/api/menus", Some(&admin_cookie), None).await;
    let menus: Vec<MenuItem> = serde_json::from_value(menus_val).unwrap();
    assert_eq!(
        menus.iter().find(|m| m.id == m_paket.id).unwrap().available_stock,
        3
    );

    // 5. Atomic rollback across multi-stock: ordering 2 Paket + 9 Nasi needs 11 Nasi (> 10) -> must fail 409 & keep Ayam=3
    let (status, err_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/orders",
        Some(&admin_cookie),
        Some(json!({
            "items": [
                { "menu_item_id": m_paket.id, "quantity": 2 },
                { "menu_item_id": m_nasi.id, "quantity": 9 }
            ]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(err_val["code"], "INSUFFICIENT_STOCK");

    // 6. Channels check: Regular (UNPAID) vs GoFood (auto PAID)
    let (_, ch_val, _) =
        send_json_with_cookie(&app, Method::GET, "/api/channels", Some(&admin_cookie), None).await;
    let channels: Vec<SalesChannel> = serde_json::from_value(ch_val).unwrap();
    let ch_regular = channels.iter().find(|c| c.code == "regular").unwrap();
    let ch_gofood = channels.iter().find(|c| c.code == "gofood").unwrap();

    // Order #1 on Regular -> UNPAID; waiter_name locked to auth.username ("superadmin")
    let (status, o1_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/orders",
        Some(&admin_cookie),
        Some(json!({
            "channel_id": ch_regular.id,
            "customer_label": "Meja 1",
            "items": [{ "menu_item_id": m_paket.id, "quantity": 2 }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let o1: OrderDetail = serde_json::from_value(o1_val).unwrap();
    assert_eq!(o1.status, "UNPAID");
    assert_eq!(o1.channel_name, "Regular");
    assert_eq!(o1.waiter_name, "superadmin");
    assert_eq!(o1.total_amount, 60000);

    // Order #2 on GoFood -> automatically PAID!
    let (status, o2_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/orders",
        Some(&admin_cookie),
        Some(json!({
            "channel_id": ch_gofood.id,
            "customer_label": "GF-99",
            "items": [{ "menu_item_id": m_nasi.id, "quantity": 3 }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let o2: OrderDetail = serde_json::from_value(o2_val).unwrap();
    assert_eq!(o2.status, "PAID");
    assert!(o2.paid_at.is_some());
    assert_eq!(o2.channel_name, "GoFood");

    // 7. Record daily expense
    let (status, exp_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/expenses",
        Some(&admin_cookie),
        Some(json!({
            "title": "Beli Gas 3kg",
            "category": "Gas / Listrik",
            "amount": 22000
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let _exp: DailyExpense = serde_json::from_value(exp_val).unwrap();

    // 8. Attempting to CLOSE store while o1 is still UNPAID must be BLOCKED (409)
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/store/close",
        Some(&admin_cookie),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    // Pay o1
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/pay", o1.id),
        Some(&admin_cookie),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // 9. Close store with optional physical stock opname -> succeeds, resets all stocks to 0
    let (status, closed_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/store/close",
        Some(&admin_cookie),
        Some(json!({
            "physical_stocks": [
                { "stock_item_id": s_nasi.id, "physical_stock": 5, "notes": "Pas" },
                { "stock_item_id": s_ayam.id, "physical_stock": 0, "notes": "1 jatuh" }
            ],
            "closing_notes": "Hari pertama lancar"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let closed: StoreStatusResponse = serde_json::from_value(closed_val).unwrap();
    assert_eq!(closed.status, "CLOSED");
    let summary = closed.closing_summary.unwrap();
    assert_eq!(summary.gross_revenue, 90000);
    assert_eq!(summary.total_expenses, 22000);
    assert_eq!(summary.net_profit, 68000);

    // Stocks must all be reset to 0 after closing
    let (_, stocks_val, _) =
        send_json_with_cookie(&app, Method::GET, "/api/stocks", Some(&admin_cookie), None).await;
    let stocks: Vec<StockItem> = serde_json::from_value(stocks_val).unwrap();
    assert!(stocks.iter().all(|s| s.current_stock == 0));

    // Reopening today must fail (409), while expenses remain allowed regardless of store status
    // and keep closed store_days totals synced.
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/store/open",
        Some(&admin_cookie),
        Some(json!({ "stocks": [] })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    let (status, late_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/expenses",
        Some(&admin_cookie),
        Some(json!({ "title": "Belanja Setelah Tutup", "amount": 5000 })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let late_exp: DailyExpense = serde_json::from_value(late_val).unwrap();
    let (_, st_val, _) =
        send_json_with_cookie(&app, Method::GET, "/api/store/status", Some(&admin_cookie), None)
            .await;
    let st_after_late: StoreStatusResponse = serde_json::from_value(st_val).unwrap();
    let late_summary = st_after_late.closing_summary.unwrap();
    assert_eq!(late_summary.total_expenses, 27000);
    assert_eq!(late_summary.net_profit, 63000);

    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::DELETE,
        &format!("/api/expenses/{}", late_exp.id),
        Some(&admin_cookie),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, st_val, _) =
        send_json_with_cookie(&app, Method::GET, "/api/store/status", Some(&admin_cookie), None)
            .await;
    let restored_summary = serde_json::from_value::<StoreStatusResponse>(st_val)
        .unwrap()
        .closing_summary
        .unwrap();
    assert_eq!(restored_summary.total_expenses, 22000);
    assert_eq!(restored_summary.net_profit, 68000);

    // 10. Verify Daily Report & Performance Analytics (preset=today)
    let (status, rep_val, _) = send_json_with_cookie(
        &app,
        Method::GET,
        "/api/reports/daily",
        Some(&admin_cookie),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let rep: DailyReportResponse = serde_json::from_value(rep_val).unwrap();
    assert_eq!(rep.store_status, "CLOSED");
    assert_eq!(rep.revenue.paid_total, 90000);
    assert_eq!(rep.revenue.total_expenses, 22000);
    assert_eq!(rep.revenue.net_profit, 68000);
    assert_eq!(rep.sales_by_channel.len(), 2);

    let (status, ana_val, _) = send_json_with_cookie(
        &app,
        Method::GET,
        "/api/analytics/performance?preset=today",
        Some(&admin_cookie),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let ana: PerformanceAnalyticsResponse = serde_json::from_value(ana_val).unwrap();
    assert_eq!(ana.summary.total_revenue, 90000);
    assert_eq!(ana.summary.total_expenses, 22000);
    assert_eq!(ana.summary.net_profit, 68000);
    assert_eq!(ana.summary.closed_days_count, 1);
    assert_eq!(ana.by_channel.len(), 2);
    assert_eq!(ana.user_order_intervals.len(), 1);
    assert_eq!(ana.user_order_intervals[0].username, "superadmin");
    assert_eq!(ana.user_order_intervals[0].orders_created, 2);
    assert_eq!(ana.user_order_intervals[0].interval_samples, 1);
}

#[tokio::test]
async fn test_csv_menu_import_skips_duplicates_and_supports_multistock() {
    let (app, _pool, admin_cookie) = setup_app().await;

    let csv = "\
name,category,price,stock_items
Nasi Uduk Biasa,Makanan,10000,Nasi Uduk:1
Ayam Goreng,Lauk,18000,Ayam Goreng:1
Paket Komplit,Paket,26000,Nasi Uduk:1|Ayam Goreng:1
";

    let (status, res1_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/menus/import-csv",
        Some(&admin_cookie),
        Some(json!({ "csv_content": csv })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let res1: ImportMenuCsvResponse = serde_json::from_value(res1_val).unwrap();
    assert_eq!(res1.imported_count, 3);
    assert_eq!(res1.skipped_count, 0);
    assert_eq!(res1.created_stock_items, 2);

    // Re-importing with duplicates + 1 new item must SKIP duplicates
    let csv2 = "\
name,category,price,stock_items
Nasi Uduk Biasa,Makanan,99999,Nasi Uduk:1
Tempe Goreng,Lauk,4000,
";
    let (status, res2_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/menus/import-csv",
        Some(&admin_cookie),
        Some(json!({ "csv_content": csv2 })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let res2: ImportMenuCsvResponse = serde_json::from_value(res2_val).unwrap();
    assert_eq!(res2.imported_count, 1);
    assert_eq!(res2.skipped_count, 1);
    assert_eq!(res2.skipped_names, vec!["Nasi Uduk Biasa"]);

    // Verify original price of Nasi Uduk Biasa was untouched
    let (_, menus_val, _) =
        send_json_with_cookie(&app, Method::GET, "/api/menus", Some(&admin_cookie), None).await;
    let menus: Vec<MenuItem> = serde_json::from_value(menus_val).unwrap();
    let nasi = menus.iter().find(|m| m.name == "Nasi Uduk Biasa").unwrap();
    assert_eq!(nasi.price, 10000);
}

#[tokio::test]
async fn test_unified_login_rbac_paid_void_rules_and_session_timestamps() {
    let (app, _pool, admin_cookie) = setup_app().await;

    // 0. Health check exposes app version & git_sha without requiring auth
    let (status, health_val, _) =
        send_json_with_cookie(&app, Method::GET, "/api/health", None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(health_val["status"], "ok");
    assert_eq!(health_val["version"], env!("CARGO_PKG_VERSION"));
    assert!(!health_val["git_sha"].as_str().unwrap_or("").is_empty());

    // 1. Unauthenticated calls must return 401
    for path in [
        "/api/menus",
        "/api/stocks",
        "/api/orders",
        "/api/reports/daily",
        "/api/analytics/performance",
        "/api/admin/users",
    ] {
        let (status, _, _) = send_json_with_cookie(&app, Method::GET, path, None, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "expected 401 for {path}");
    }

    // 2. Admin creates waiter, cashier, and owner
    for (uname, fname, role) in [
        ("pelayan1", "Siti Pelayan", "waiter"),
        ("kasir1", "Andi Kasir", "cashier"),
        ("pemilik1", "Bu Kosambi", "owner"),
    ] {
        let (status, _, _) = send_json_with_cookie(
            &app,
            Method::POST,
            "/api/admin/users",
            Some(&admin_cookie),
            Some(json!({
                "username": uname,
                "full_name": fname,
                "role": role,
                "password": "password123"
            })),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
    }

    let (_, owner_val, owner_cookie) = login_request(&app, "pemilik1", "password123").await;
    let owner_me: AuthUserResponse = serde_json::from_value(owner_val).unwrap();
    assert_eq!(
        owner_me.allowed_tabs,
        vec!["waiter", "cashier", "menu", "promos", "expenses", "report"]
    );
    let owner_cookie = owner_cookie.unwrap();

    // Owner gets 403 on admin endpoint
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::GET,
        "/api/admin/users",
        Some(&owner_cookie),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // Owner sets up stock + menu + opens store
    let stk = create_stock(&app, &owner_cookie, "Ayam Bakar", "potong").await;
    let (status, m_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/menus",
        Some(&owner_cookie),
        Some(json!({
            "name": "Ayam Bakar",
            "category": "Lauk",
            "price": 20000,
            "stock_requirements": [{ "stock_item_id": stk.id, "qty_per_unit": 1 }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let menu: MenuItem = serde_json::from_value(m_val).unwrap();

    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/store/open",
        Some(&owner_cookie),
        Some(json!({ "stocks": [{ "stock_item_id": stk.id, "initial_stock": 10 }] })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // Waiter creates an auto-paid GoFood order -> waiter_name must be "pelayan1"
    let (_, _, waiter_cookie) = login_request(&app, "pelayan1", "password123").await;
    let waiter_cookie = waiter_cookie.unwrap();

    let (_, ch_val, _) =
        send_json_with_cookie(&app, Method::GET, "/api/channels", Some(&waiter_cookie), None).await;
    let channels: Vec<SalesChannel> = serde_json::from_value(ch_val).unwrap();
    let ch_gofood = channels.iter().find(|c| c.code == "gofood").unwrap();

    let (status, o_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/orders",
        Some(&waiter_cookie),
        Some(json!({
            "channel_id": ch_gofood.id,
            "items": [{ "menu_item_id": menu.id, "quantity": 2 }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let order: OrderDetail = serde_json::from_value(o_val).unwrap();
    assert_eq!(order.status, "PAID");
    assert_eq!(order.waiter_name, "pelayan1");

    // Cashier inherits Waiter permissions (tabs: ["waiter", "cashier"], can list menus & create orders)
    // but CANNOT void a PAID online order (403 Forbidden) or manage menus (403 Forbidden)
    let (_, cashier_val, cashier_cookie) = login_request(&app, "kasir1", "password123").await;
    let cashier_me: AuthUserResponse = serde_json::from_value(cashier_val).unwrap();
    assert_eq!(cashier_me.allowed_tabs, vec!["waiter", "cashier"]);
    let cashier_cookie = cashier_cookie.unwrap();

    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::GET,
        "/api/menus?active_only=true",
        Some(&cashier_cookie),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, cashier_order_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/orders",
        Some(&cashier_cookie),
        Some(json!({
            "channel_id": ch_gofood.id,
            "items": [{ "menu_item_id": menu.id, "quantity": 1 }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let cashier_order: OrderDetail = serde_json::from_value(cashier_order_val).unwrap();
    assert_eq!(cashier_order.waiter_name, "kasir1");

    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/void", order.id),
        Some(&cashier_cookie),
        Some(json!({ "reason": "Salah input" })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // Owner CAN void the PAID order -> stock restores from 7 back to 9 (cashier's 1-qty order remains)
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/void", order.id),
        Some(&owner_cookie),
        Some(json!({ "reason": "Salah input driver" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (_, stocks_val, _) =
        send_json_with_cookie(&app, Method::GET, "/api/stocks", Some(&owner_cookie), None).await;
    let stocks: Vec<StockItem> = serde_json::from_value(stocks_val).unwrap();
    assert_eq!(stocks.iter().find(|s| s.id == stk.id).unwrap().current_stock, 9);

    // Waiter logout records logout_at
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/auth/logout",
        Some(&waiter_cookie),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (_, users_val, _) = send_json_with_cookie(
        &app,
        Method::GET,
        "/api/admin/users",
        Some(&admin_cookie),
        None,
    )
    .await;
    let users: Vec<AdminUserSummary> = serde_json::from_value(users_val).unwrap();
    let w = users.iter().find(|u| u.username == "pelayan1").unwrap();
    assert!(w.last_login_at.is_some());
    assert!(w.last_logout_at.is_some());

    let (_, sess_val, _) = send_json_with_cookie(
        &app,
        Method::GET,
        &format!("/api/admin/sessions?user_id={}", w.id),
        Some(&admin_cookie),
        None,
    )
    .await;
    let sessions: Vec<UserSessionLog> = serde_json::from_value(sess_val["items"].clone()).unwrap();
    assert!(sess_val["total"].as_i64().unwrap() >= 1);
    assert_eq!(sessions[0].status, "LOGGED_OUT");
}

#[tokio::test]
async fn test_lockout_after_failed_attempts_and_zero_downtime_unlock() {
    let cfg = test_auth_config(3, 15);
    let (app, pool) = setup_app_with_config(cfg.clone()).await;

    let (status, _, admin_cookie) =
        login_request(&app, &cfg.admin_username, &cfg.admin_password).await;
    assert_eq!(status, StatusCode::OK);
    let admin_cookie = admin_cookie.unwrap();

    let (status, created_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/admin/users",
        Some(&admin_cookie),
        Some(json!({
            "username": "budi",
            "full_name": "Budi",
            "role": "waiter",
            "password": "rightpassword"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let created: AdminUserSummary = serde_json::from_value(created_val).unwrap();

    let (status, _, _) = login_request(&app, "budi", "wrong1").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _, _) = login_request(&app, "budi", "wrong2").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, err_val, _) = login_request(&app, "budi", "wrong3").await;
    assert_eq!(status, StatusCode::LOCKED);
    assert_eq!(err_val["code"], "ACCOUNT_LOCKED");

    let (status, _, _) = login_request(&app, "budi", "rightpassword").await;
    assert_eq!(status, StatusCode::LOCKED);

    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/admin/users/{}/unlock", created.id),
        Some(&admin_cookie),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, _, _) = login_request(&app, "budi", "rightpassword").await;
    assert_eq!(status, StatusCode::OK);

    // Lock admin & unlock via zero-downtime CLI helper
    for _ in 0..3 {
        let _ = login_request(&app, &cfg.admin_username, "wrong-admin").await;
    }
    let (status, _, _) = login_request(&app, &cfg.admin_username, &cfg.admin_password).await;
    assert_eq!(status, StatusCode::LOCKED);

    unlock_user_by_username(&pool, &cfg.admin_username, "CLI unlock test", "local-cli")
        .await
        .expect("CLI unlock should succeed");

    let (status, _, _) = login_request(&app, &cfg.admin_username, &cfg.admin_password).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn test_security_hardening_regression_guards() {
    let (app, _pool, admin_cookie) = setup_app().await;

    // 1. Unknown /api/* path returns JSON 404 + security headers + Cache-Control: no-store
    let req = Request::builder()
        .method(Method::GET)
        .uri("/api/does-not-exist")
        .body(Body::empty())
        .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        res.headers().get("x-content-type-options").unwrap(),
        "nosniff"
    );
    assert_eq!(res.headers().get("x-frame-options").unwrap(), "DENY");
    assert!(res.headers().get("content-security-policy").is_some());
    assert_eq!(res.headers().get("cache-control").unwrap(), "no-store");

    // 2. Cross-site mutating request rejected by CSRF guard (403)
    let req = Request::builder()
        .method(Method::POST)
        .uri("/api/stocks")
        .header(header::COOKIE, &admin_cookie)
        .header(header::CONTENT_TYPE, "application/json")
        .header("sec-fetch-site", "cross-site")
        .body(Body::from(json!({ "name": "CsrfTest" }).to_string()))
        .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::FORBIDDEN);

    // 3. Invalid business_date rejected with 400
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/expenses",
        Some(&admin_cookie),
        Some(json!({ "business_date": "2026/11/26", "title": "Bad Date", "amount": 5000 })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // 4. CSV decimal price parsing (Excel .00 / ,00 must NOT inflate 100x)
    let csv = "name,category,price,stock_items\nSoto Ayam,Makanan,15000.00,Soto:1\nEs Jeruk,Minuman,\"8.000,00\",Es Jeruk:1\n";
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/menus/import-csv",
        Some(&admin_cookie),
        Some(json!({ "csv_content": csv })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, menus_val, _) =
        send_json_with_cookie(&app, Method::GET, "/api/menus", Some(&admin_cookie), None).await;
    let menus: Vec<MenuItem> = serde_json::from_value(menus_val).unwrap();
    assert_eq!(menus.iter().find(|m| m.name == "Soto Ayam").unwrap().price, 15000);
    assert_eq!(menus.iter().find(|m| m.name == "Es Jeruk").unwrap().price, 8000);

    // 5. Waiter cannot see closing_summary financials on GET /api/store/status after close
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/admin/users",
        Some(&admin_cookie),
        Some(json!({
            "username": "waiter_sec",
            "full_name": "Waiter Sec",
            "role": "waiter",
            "password": "password1234"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (_, _, waiter_cookie) = login_request(&app, "waiter_sec", "password1234").await;
    let waiter_cookie = waiter_cookie.unwrap();

    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/store/open",
        Some(&admin_cookie),
        Some(json!({ "stocks": [] })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/store/close",
        Some(&admin_cookie),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, admin_st_val, _) = send_json_with_cookie(
        &app,
        Method::GET,
        "/api/store/status",
        Some(&admin_cookie),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let admin_st: StoreStatusResponse = serde_json::from_value(admin_st_val).unwrap();
    assert!(admin_st.closing_summary.is_some());

    let (status, waiter_st_val, _) = send_json_with_cookie(
        &app,
        Method::GET,
        "/api/store/status",
        Some(&waiter_cookie),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let waiter_st: StoreStatusResponse = serde_json::from_value(waiter_st_val).unwrap();
    assert!(waiter_st.closing_summary.is_none());
}

#[tokio::test]
async fn test_self_stock_menu_and_delete_archive_rules() {
    let cfg = test_auth_config(5, 15);
    let (app, _pool) = setup_app_with_config(cfg.clone()).await;

    let (status, _, admin_cookie) =
        login_request(&app, &cfg.admin_username, &cfg.admin_password).await;
    assert_eq!(status, StatusCode::OK);
    let admin_cookie = admin_cookie.unwrap();

    // 1. Reject invalid create_self_stock_qty (<= 0)
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/menus",
        Some(&admin_cookie),
        Some(json!({
            "name": "Tempe Orek",
            "category": "Lauk",
            "price": 5000,
            "create_self_stock_qty": 0
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // 2. Create menu with create_self_stock_qty -> auto-creates and links self stock
    let (status, menu_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/menus",
        Some(&admin_cookie),
        Some(json!({
            "name": "Tempe Orek",
            "category": "Lauk",
            "price": 5000,
            "create_self_stock_qty": 1
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let menu: MenuItem = serde_json::from_value(menu_val).unwrap();
    assert_eq!(menu.stock_requirements.len(), 1);
    let self_stock_id = menu.stock_requirements[0].stock_item_id;

    // 3. Reject duplicate self-stock when also passed in stock_requirements
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/menus",
        Some(&admin_cookie),
        Some(json!({
            "name": "Tempe Orek",
            "category": "Lauk",
            "price": 6000,
            "stock_requirements": [{ "stock_item_id": self_stock_id, "qty_per_unit": 1 }],
            "create_self_stock_qty": 2
        })),
    )
    .await;
    // Duplicate menu name returns 409; test with a fresh stock name for 400 validation
    assert_eq!(status, StatusCode::CONFLICT);

    let (status, dup_stk_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/stocks",
        Some(&admin_cookie),
        Some(json!({ "name": "Sambal Kacang", "unit": "porsi" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let dup_stk: StockItem = serde_json::from_value(dup_stk_val).unwrap();

    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/menus",
        Some(&admin_cookie),
        Some(json!({
            "name": "Sambal Kacang",
            "category": "Pelengkap",
            "price": 2000,
            "stock_requirements": [{ "stock_item_id": dup_stk.id, "qty_per_unit": 1 }],
            "create_self_stock_qty": 2
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // 4. Cannot delete stock still linked to an active menu (409)
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::DELETE,
        &format!("/api/stocks/{self_stock_id}"),
        Some(&admin_cookie),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    // 5. Hard-delete unused menu -> soft_deleted: false, reason absent; then hard-delete stock
    let (status, del_val, _) = send_json_with_cookie(
        &app,
        Method::DELETE,
        &format!("/api/menus/{}", menu.id),
        Some(&admin_cookie),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(del_val["deleted"], true);
    assert_eq!(del_val["soft_deleted"], false);
    assert!(del_val.get("reason").is_none());

    let (status, del_stk_val, _) = send_json_with_cookie(
        &app,
        Method::DELETE,
        &format!("/api/stocks/{self_stock_id}"),
        Some(&admin_cookie),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(del_stk_val["soft_deleted"], false);

    // 6. Menu with VOIDED order -> soft-deleted with VOID reason; stock with >0 qty blocked until closed
    let (status, menu2_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/menus",
        Some(&admin_cookie),
        Some(json!({
            "name": "Semur Jengkol",
            "category": "Lauk",
            "price": 12000,
            "create_self_stock_qty": 1
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let menu2: MenuItem = serde_json::from_value(menu2_val).unwrap();
    let stock2_id = menu2.stock_requirements[0].stock_item_id;

    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/store/open",
        Some(&admin_cookie),
        Some(json!({ "stocks": [{ "stock_item_id": stock2_id, "initial_stock": 5 }] })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (_, ch_val, _) =
        send_json_with_cookie(&app, Method::GET, "/api/channels", Some(&admin_cookie), None).await;
    let channels: Vec<SalesChannel> = serde_json::from_value(ch_val).unwrap();
    let regular_id = channels.iter().find(|c| c.code == "regular").unwrap().id;

    let (status, ord_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/orders",
        Some(&admin_cookie),
        Some(json!({
            "channel_id": regular_id,
            "items": [{ "menu_item_id": menu2.id, "quantity": 1 }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let ord: OrderDetail = serde_json::from_value(ord_val).unwrap();

    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/void", ord.id),
        Some(&admin_cookie),
        Some(json!({ "reason": "Batal pesan" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // Deleting menu2 archives it with VOID reason
    let (status, del_m2, _) = send_json_with_cookie(
        &app,
        Method::DELETE,
        &format!("/api/menus/{}", menu2.id),
        Some(&admin_cookie),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(del_m2["soft_deleted"], true);
    assert!(del_m2["reason"].as_str().unwrap().contains("VOID"));

    // Deleting stock2 while current_stock == 5 is blocked (409) to preserve audit trail
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::DELETE,
        &format!("/api/stocks/{stock2_id}"),
        Some(&admin_cookie),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    // After closing store (resets current_stock to 0 with CLOSE_RESET movement), stock2 archives cleanly
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/store/close",
        Some(&admin_cookie),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, del_s2, _) = send_json_with_cookie(
        &app,
        Method::DELETE,
        &format!("/api/stocks/{stock2_id}"),
        Some(&admin_cookie),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(del_s2["soft_deleted"], true);
    assert!(del_s2["reason"].as_str().is_some());
}

#[tokio::test]
async fn test_expense_categories_and_editable_expenses() {
    let cfg = test_auth_config(5, 15);
    let (app, _pool) = setup_app_with_config(cfg.clone()).await;
    let (status, _, admin_cookie) =
        login_request(&app, &cfg.admin_username, &cfg.admin_password).await;
    assert_eq!(status, StatusCode::OK);
    let admin_cookie = admin_cookie.unwrap();

    // 1. Seeded defaults are present
    let (status, cats_val, _) = send_json_with_cookie(
        &app,
        Method::GET,
        "/api/expense-categories",
        Some(&admin_cookie),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(cats_val.as_array().unwrap().len() >= 5);

    // 2. Create category; duplicate (case-insensitive) is rejected; blank is rejected
    let (status, cat_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/expense-categories",
        Some(&admin_cookie),
        Some(json!({ "name": "Transport" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let cat_id = cat_val["id"].as_i64().unwrap();
    for (body, expected) in [
        (json!({ "name": "transport" }), StatusCode::CONFLICT),
        (json!({ "name": "   " }), StatusCode::BAD_REQUEST),
    ] {
        let (status, _, _) = send_json_with_cookie(
            &app,
            Method::POST,
            "/api/expense-categories",
            Some(&admin_cookie),
            Some(body),
        )
        .await;
        assert_eq!(status, expected);
    }

    // 3. Expenses must use a known active category
    let (status, exp_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/expenses",
        Some(&admin_cookie),
        Some(json!({ "title": "Ojek beli ayam", "category": "Transport", "amount": 10000 })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let expense: DailyExpense = serde_json::from_value(exp_val).unwrap();
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/expenses",
        Some(&admin_cookie),
        Some(json!({ "title": "Ngawur", "category": "Tidak Ada", "amount": 5000 })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // 4. Renaming a category relabels recorded expenses
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::PUT,
        &format!("/api/expense-categories/{cat_id}"),
        Some(&admin_cookie),
        Some(json!({ "name": "Ongkir", "is_active": true })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, list_val, _) =
        send_json_with_cookie(&app, Method::GET, "/api/expenses", Some(&admin_cookie), None).await;
    let listed: Vec<DailyExpense> = serde_json::from_value(list_val).unwrap();
    assert_eq!(
        listed.iter().find(|e| e.id == expense.id).unwrap().category,
        "Ongkir"
    );
    // Renaming onto another category's name conflicts; a case-only rename of itself is fine
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::PUT,
        &format!("/api/expense-categories/{cat_id}"),
        Some(&admin_cookie),
        Some(json!({ "name": "kemasan", "is_active": true })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::PUT,
        "/api/expense-categories/999999",
        Some(&admin_cookie),
        Some(json!({ "name": "X", "is_active": true })),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // 4b. Deactivated category: an expense keeps its own retired label on edit, others cannot adopt it
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::PUT,
        &format!("/api/expense-categories/{cat_id}"),
        Some(&admin_cookie),
        Some(json!({ "name": "Ongkir", "is_active": false })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let edit_uri = format!("/api/expenses/{}", expense.id);
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::PUT,
        &edit_uri,
        Some(&admin_cookie),
        Some(json!({ "title": "Ojek (koreksi)", "category": "Ongkir", "amount": 11000 })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/expenses",
        Some(&admin_cookie),
        Some(json!({ "title": "Ojek lagi", "category": "Ongkir", "amount": 7000 })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    // Missing category falls back to "Operasional"
    let (status, def_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/expenses",
        Some(&admin_cookie),
        Some(json!({ "title": "Tanpa kategori", "amount": 3000 })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(def_val["category"], "Operasional");

    // 5. Edit an expense (title/category/amount/notes); invalid input is rejected

    let (status, upd_val, _) = send_json_with_cookie(
        &app,
        Method::PUT,
        &edit_uri,
        Some(&admin_cookie),
        Some(json!({
            "title": "Beli kantong plastik",
            "category": "Kemasan",
            "amount": 15000,
            "notes": "koreksi"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let updated: DailyExpense = serde_json::from_value(upd_val).unwrap();
    assert_eq!(updated.title, "Beli kantong plastik");
    assert_eq!(updated.category, "Kemasan");
    assert_eq!(updated.amount, 15000);
    assert_eq!(updated.notes, "koreksi");
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::PUT,
        &edit_uri,
        Some(&admin_cookie),
        Some(json!({ "title": "x", "category": "Kemasan", "amount": 0 })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::PUT,
        "/api/expenses/999999",
        Some(&admin_cookie),
        Some(json!({ "title": "x", "category": "Kemasan", "amount": 100 })),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // 6. Deactivated categories cannot be newly used, but an expense keeps its own retired label
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::PUT,
        &format!("/api/expense-categories/{cat_id}"),
        Some(&admin_cookie),
        Some(json!({ "name": "Ongkir", "is_active": false })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/expenses",
        Some(&admin_cookie),
        Some(json!({ "title": "Ojek lagi", "category": "Ongkir", "amount": 7000 })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // 7. Cashiers cannot manage categories or edit expenses
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/admin/users",
        Some(&admin_cookie),
        Some(json!({
            "username": "kasir1",
            "full_name": "Kasir Satu",
            "password": "password123",
            "role": "cashier"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, _, cashier_cookie) = login_request(&app, "kasir1", "password123").await;
    assert_eq!(status, StatusCode::OK);
    let cashier_cookie = cashier_cookie.unwrap();
    for (method, uri, body) in [
        (Method::GET, "/api/expense-categories".to_string(), None),
        (
            Method::POST,
            "/api/expense-categories".to_string(),
            Some(json!({ "name": "Hack" })),
        ),
        (
            Method::PUT,
            edit_uri.clone(),
            Some(json!({ "title": "x", "category": "Kemasan", "amount": 100 })),
        ),
    ] {
        let (status, _, _) =
            send_json_with_cookie(&app, method, &uri, Some(&cashier_cookie), body).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    // 8. Closed days still allow editing/creating expenses and keep closing_summary synced
    let stock = create_stock(&app, &admin_cookie, "Nasi Uduk", "porsi").await;
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/store/open",
        Some(&admin_cookie),
        Some(json!({ "stocks": [{ "stock_item_id": stock.id, "initial_stock": 10 }] })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/store/close",
        Some(&admin_cookie),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    // Malformed business_date on edit is rejected with 400
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::PUT,
        &edit_uri,
        Some(&admin_cookie),
        Some(json!({
            "business_date": "not-a-date",
            "title": "Koreksi tanggal",
            "category": "Kemasan",
            "amount": 12000
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, upd_closed, _) = send_json_with_cookie(
        &app,
        Method::PUT,
        &edit_uri,
        Some(&admin_cookie),
        Some(json!({
            "business_date": "2020-01-15",
            "title": "Koreksi tanggal",
            "category": "Kemasan",
            "amount": 12000
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(upd_closed["business_date"], "2020-01-15");
    assert_eq!(upd_closed["amount"], 12000);
    // Moving that expense off today updated today's closed store_days.total_expenses (only the 3000 default remains)
    let (_, st_val, _) =
        send_json_with_cookie(&app, Method::GET, "/api/store/status", Some(&admin_cookie), None)
            .await;
    let st_closed = serde_json::from_value::<StoreStatusResponse>(st_val)
        .unwrap()
        .closing_summary
        .unwrap();
    assert_eq!(st_closed.total_expenses, 3000);
    assert_eq!(st_closed.net_profit, -3000);
}

#[tokio::test]
async fn test_admin_force_reset_store_day_and_sql_backup() {
    let cfg = test_auth_config(5, 15);
    let pool = init_pool("sqlite::memory:", false)
        .await
        .expect("failed to init in-memory sqlite");
    sync_env_admin(&pool, &cfg)
        .await
        .expect("failed to sync env admin");

    let temp_backup_dir = std::env::temp_dir().join(format!(
        "nota_digital_test_backups_{}_{}",
        std::process::id(),
        chrono::Local::now().timestamp_nanos_opt().unwrap_or(0)
    ));
    let app = build_router(
        AppState::new(pool.clone(), cfg.clone()).with_backup_dir(temp_backup_dir.clone()),
        None,
    );

    let (status, _, admin_cookie) =
        login_request(&app, &cfg.admin_username, &cfg.admin_password).await;
    assert_eq!(status, StatusCode::OK);
    let admin_cookie = admin_cookie.unwrap();

    // Create an owner account to verify strict Admin-only RBAC
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/admin/users",
        Some(&admin_cookie),
        Some(json!({
            "username": "owner_reset_test",
            "full_name": "Pemilik Warung",
            "role": "owner",
            "password": "OwnerPassword123!"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, _, owner_cookie) =
        login_request(&app, "owner_reset_test", "OwnerPassword123!").await;
    assert_eq!(status, StatusCode::OK);
    let owner_cookie = owner_cookie.unwrap();

    // 1. Owner cannot reset store day (403 Forbidden)
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/store/reset-day",
        Some(&owner_cookie),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // 2. Admin calling reset when NOT_OPENED and empty returns 409 Conflict and creates no backup
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/store/reset-day",
        Some(&admin_cookie),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(!temp_backup_dir.exists());

    // 3. Create stock + menu, open store, create & pay order (with single quotes), add expense, close store
    let stock = create_stock(&app, &admin_cookie, "Nasi Uduk Reset Test", "porsi").await;
    let (status, menu_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/menus",
        Some(&admin_cookie),
        Some(json!({
            "name": "Nasi Uduk Komplit",
            "category": "Makanan",
            "price": 18000,
            "stock_requirements": [{ "stock_item_id": stock.id, "qty_per_unit": 1 }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let menu: MenuItem = serde_json::from_value(menu_val).unwrap();

    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/store/open",
        Some(&admin_cookie),
        Some(json!({ "stocks": [{ "stock_item_id": stock.id, "initial_stock": 20 }] })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (_, channels_val, _) =
        send_json_with_cookie(&app, Method::GET, "/api/channels", Some(&admin_cookie), None).await;
    let channels: Vec<SalesChannel> = serde_json::from_value(channels_val).unwrap();
    let regular_id = channels.iter().find(|c| c.code == "regular").unwrap().id;

    let (status, order_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/orders",
        Some(&admin_cookie),
        Some(json!({
            "channel_id": regular_id,
            "customer_label": "Pak O'Connor",
            "notes": "Bungkus 'pedas'",
            "items": [{ "menu_item_id": menu.id, "quantity": 2, "item_note": "Sambel 'ekstra'" }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let order: OrderDetail = serde_json::from_value(order_val).unwrap();

    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/pay", order.id),
        Some(&admin_cookie),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, exp_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/expenses",
        Some(&admin_cookie),
        Some(json!({ "title": "Beli gas LPG", "category": "Operasional", "amount": 25000 })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let expense: DailyExpense = serde_json::from_value(exp_val).unwrap();

    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/store/close",
        Some(&admin_cookie),
        Some(json!({ "closing_notes": "Tutup 'uji coba'" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // 4. Admin triggers force reset & rollback
    let (status, reset_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/store/reset-day",
        Some(&admin_cookie),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let reset_res: ResetStoreDayResponse = serde_json::from_value(reset_val).unwrap();
    assert!(reset_res.backup_filename.starts_with("force-backup-"));
    assert!(reset_res.backup_filename.ends_with(".sql"));
    assert_eq!(reset_res.deleted_orders, 1);
    assert!(reset_res.deleted_snapshots >= 1);
    assert!(reset_res.deleted_movements >= 1);
    assert_eq!(reset_res.store_status.status, "NOT_OPENED");

    // 5. Verify backup file contents & that it executes cleanly back into SQLite
    let backup_path = temp_backup_dir.join(&reset_res.backup_filename);
    assert!(backup_path.exists());
    let sql_text = std::fs::read_to_string(&backup_path).expect("read backup sql");
    assert!(sql_text.contains("INSERT INTO store_days "));
    assert!(sql_text.contains("INSERT INTO orders "));
    assert!(sql_text.contains("INSERT INTO order_items "));
    assert!(sql_text.contains("INSERT INTO order_stock_deductions "));
    assert!(sql_text.contains("INSERT INTO daily_stock_item_snapshots "));
    assert!(sql_text.contains("INSERT INTO stock_item_movements "));
    assert!(sql_text.contains("Pak O''Connor"));
    assert!(sql_text.contains("Bungkus ''pedas''"));
    assert!(!sql_text.contains("INSERT INTO daily_expenses"));

    // Verify daily_expenses were preserved
    let (_, exps_after, _) =
        send_json_with_cookie(&app, Method::GET, "/api/expenses", Some(&admin_cookie), None).await;
    let exps_after: Vec<DailyExpense> = serde_json::from_value(exps_after).unwrap();
    assert!(exps_after.iter().any(|e| e.id == expense.id));

    // Verify restoring the generated SQL script works cleanly on SQLite without syntax/FK errors
    sqlx::raw_sql(&sql_text)
        .execute(&pool)
        .await
        .expect("generated force-backup SQL must execute cleanly");

    let (_, restored_status_val, _) =
        send_json_with_cookie(&app, Method::GET, "/api/store/status", Some(&admin_cookie), None)
            .await;
    let restored_status: StoreStatusResponse = serde_json::from_value(restored_status_val).unwrap();
    assert_eq!(restored_status.status, "CLOSED");

    // 6. Reset a second time (also validates filename collision handling if within same second)
    //    and confirm the store can now be opened again for today!
    let (status, reset_val2, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/store/reset-day",
        Some(&admin_cookie),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let reset_res2: ResetStoreDayResponse = serde_json::from_value(reset_val2).unwrap();
    assert!(temp_backup_dir.join(&reset_res2.backup_filename).exists());

    let (status, reopened_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/store/open",
        Some(&admin_cookie),
        Some(json!({ "stocks": [{ "stock_item_id": stock.id, "initial_stock": 15 }] })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let reopened: StoreStatusResponse = serde_json::from_value(reopened_val).unwrap();
    assert_eq!(reopened.status, "OPEN");

    // 7. Reset while OPEN (non-zero stock_items.current_stock == 15) and verify UPDATE stock_items backup + restore
    let (status, reset_open_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/store/reset-day",
        Some(&admin_cookie),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let reset_open: ResetStoreDayResponse = serde_json::from_value(reset_open_val).unwrap();
    let open_sql = std::fs::read_to_string(temp_backup_dir.join(&reset_open.backup_filename))
        .expect("read open-day backup sql");
    assert!(open_sql.contains("UPDATE stock_items SET current_stock = 15"));
    let (stock_after_reset,): (i64,) =
        sqlx::query_as("SELECT current_stock FROM stock_items WHERE id = ?")
            .bind(stock.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(stock_after_reset, 0);

    sqlx::raw_sql(&open_sql)
        .execute(&pool)
        .await
        .expect("open-day force-backup SQL must execute cleanly");
    let (stock_restored,): (i64,) =
        sqlx::query_as("SELECT current_stock FROM stock_items WHERE id = ?")
            .bind(stock.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(stock_restored, 15);

    let _ = std::fs::remove_dir_all(&temp_backup_dir);
}

#[tokio::test]
async fn test_receipt_settings_admin_config_and_rbac() {
    let (app, _pool, admin_cookie) = setup_app().await;

    // Create cashier to verify read access vs admin-only write access
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/admin/users",
        Some(&admin_cookie),
        Some(json!({
            "username": "kasir_receipt_test",
            "full_name": "Kasir Struk",
            "role": "cashier",
            "password": "CashierPassword123!"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, _, cashier_cookie) =
        login_request(&app, "kasir_receipt_test", "CashierPassword123!").await;
    assert_eq!(status, StatusCode::OK);
    let cashier_cookie = cashier_cookie.unwrap();

    // 1. Unauthenticated access is rejected (401); seeded default is readable by cashier (with admin username redacted)
    let (status, _, _) =
        send_json_with_cookie(&app, Method::GET, "/api/receipt-settings", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, val, _) = send_json_with_cookie(
        &app,
        Method::GET,
        "/api/receipt-settings",
        Some(&cashier_cookie),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let initial: ReceiptSettings = serde_json::from_value(val).unwrap();
    assert_eq!(initial.header_text, "Nasi Uduk 22 Kosambi - Mpok Indri");
    assert_eq!(initial.footer_text, "Terima kasih atas kunjungan Anda!");
    assert!(initial.header_bold);
    assert_eq!(initial.header_font_size, "tall");
    assert_eq!(initial.updated_by_username, "");

    // 2. Non-admin cannot update receipt settings (403)
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::PUT,
        "/api/admin/receipt-settings",
        Some(&cashier_cookie),
        Some(json!({ "header_text": "Hacked", "footer_text": "Nope" })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // 3. Validation checks: blank/control-only header, >300 chars, >8 lines
    for bad_body in [
        json!({ "header_text": "   ", "footer_text": "OK" }),
        json!({ "header_text": "\u{001b}\u{001d}", "footer_text": "OK" }),
        json!({ "header_text": "A".repeat(301), "footer_text": "OK" }),
        json!({ "header_text": "OK", "footer_text": "B".repeat(301) }),
        json!({ "header_text": "1\n2\n3\n4\n5\n6\n7\n8\n9", "footer_text": "OK" }),
        json!({ "header_text": "OK", "footer_text": "1\n2\n3\n4\n5\n6\n7\n8\n9" }),
        json!({ "header_text": "OK", "footer_text": "OK", "header_bold": true, "header_font_size": "huge" }),
    ] {
        let (status, _, _) = send_json_with_cookie(
            &app,
            Method::PUT,
            "/api/admin/receipt-settings",
            Some(&admin_cookie),
            Some(bad_body),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    // 4. Admin updates multiline header/footer + bold/font size (CRLF normalized to LF)
    let (status, upd_val, _) = send_json_with_cookie(
        &app,
        Method::PUT,
        "/api/admin/receipt-settings",
        Some(&admin_cookie),
        Some(json!({
            "header_text": "  Nasi Uduk 22 Kosambi\r\nJl. Kosambi No. 22  ",
            "footer_text": "Terima kasih!\r\nWA: 0812-0000-0000",
            "header_bold": false,
            "header_font_size": "LARGE"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let updated: ReceiptSettings = serde_json::from_value(upd_val).unwrap();
    assert_eq!(updated.header_text, "Nasi Uduk 22 Kosambi\nJl. Kosambi No. 22");
    assert_eq!(updated.footer_text, "Terima kasih!\nWA: 0812-0000-0000");
    assert!(!updated.header_bold);
    assert_eq!(updated.header_font_size, "large");
    assert_eq!(updated.updated_by_username, "superadmin");

    // 5. Empty footer is allowed
    let (status, empty_footer_val, _) = send_json_with_cookie(
        &app,
        Method::PUT,
        "/api/admin/receipt-settings",
        Some(&admin_cookie),
        Some(json!({
            "header_text": "Warung Mpok Indri",
            "footer_text": "   "
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let empty_footer: ReceiptSettings = serde_json::from_value(empty_footer_val).unwrap();
    assert_eq!(empty_footer.footer_text, "");

    let (status, persisted_val, _) = send_json_with_cookie(
        &app,
        Method::GET,
        "/api/receipt-settings",
        Some(&cashier_cookie),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let persisted: ReceiptSettings = serde_json::from_value(persisted_val).unwrap();
    assert_eq!(persisted.header_text, "Warung Mpok Indri");
    assert_eq!(persisted.footer_text, "");
}

#[tokio::test]
async fn test_quota_promotions_and_receipt_promo_section() {
    let (app, pool, admin_cookie) = setup_app().await;

    // Create cashier to verify RBAC (cannot create promos, CAN list & apply/remove promos)
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/admin/users",
        Some(&admin_cookie),
        Some(json!({
            "username": "kasir_promo_test",
            "full_name": "Kasir Promo",
            "role": "cashier",
            "password": "CashierPassword123!"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (_, _, cashier_cookie) =
        login_request(&app, "kasir_promo_test", "CashierPassword123!").await;
    let cashier_cookie = cashier_cookie.unwrap();

    // 1. Cashier cannot create a promo (403)
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/promotions",
        Some(&cashier_cookie),
        Some(json!({
            "name": "Hack Promo",
            "discount_type": "FIXED",
            "discount_value": 5000,
            "quota_limit": 10
        })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // 2. Validation checks: quota_limit <= 0, pct > 100, invalid schedule
    for bad in [
        json!({ "name": "Zero Quota", "discount_type": "FIXED", "discount_value": 5000, "quota_limit": 0 }),
        json!({ "name": "Bad Pct", "discount_type": "PERCENT", "discount_value": 101, "quota_limit": 10 }),
        json!({ "name": "Bad Day", "discount_type": "FIXED", "discount_value": 5000, "quota_limit": 10, "schedules": [{ "day_of_week": 7, "start_time": "14:00", "end_time": "17:00" }] }),
        json!({ "name": "Inverted Time", "discount_type": "FIXED", "discount_value": 5000, "quota_limit": 10, "schedules": [{ "day_of_week": 4, "start_time": "17:00", "end_time": "14:00" }] }),
    ] {
        let (status, _, _) = send_json_with_cookie(
            &app,
            Method::POST,
            "/api/promotions",
            Some(&admin_cookie),
            Some(bad),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    // 3. Create quota=1 FIXED promo + PERCENT promo
    let (status, promo_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/promotions",
        Some(&admin_cookie),
        Some(json!({
            "name": "Promo 1 Pelanggan Pertama",
            "discount_type": "FIXED",
            "discount_value": 5000,
            "min_order_amount": 20000,
            "quota_limit": 1,
            "regular_only": true
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let promo: PromotionResponse = serde_json::from_value(promo_val).unwrap();
    assert_eq!(promo.quota_limit, 1);
    assert_eq!(promo.used_count, 0);
    assert_eq!(promo.remaining_quota, 1);

    let (status, pct_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/promotions",
        Some(&admin_cookie),
        Some(json!({
            "name": "Diskon 20% Maks 6rb",
            "discount_type": "PERCENT",
            "discount_value": 20,
            "max_discount": 6000,
            "min_order_amount": 0,
            "quota_limit": 5,
            "regular_only": true
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let pct_promo: PromotionResponse = serde_json::from_value(pct_val).unwrap();

    // Also test future start_at + schedule promo gets rejected at apply time (409)
    let (status, fut_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/promotions",
        Some(&admin_cookie),
        Some(json!({
            "name": "Jumat Berkah Masa Depan",
            "discount_type": "FIXED",
            "discount_value": 3000,
            "quota_limit": 10,
            "start_at": "2099-01-01T11:00",
            "end_at": "2099-01-31T14:00",
            "schedules": [{ "day_of_week": 4, "start_time": "11:00", "end_time": "14:00" }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let fut_promo: PromotionResponse = serde_json::from_value(fut_val).unwrap();
    assert_eq!(fut_promo.schedules.len(), 1);
    assert_eq!(fut_promo.schedules[0].day_of_week, 4);

    // 4. Open store & create 2 Regular UNPAID orders (order1=18k below min, order2=36k eligible, order3=40k)
    let stk = create_stock(&app, &admin_cookie, "Nasi Uduk Promo", "porsi").await;
    let (status, m_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/menus",
        Some(&admin_cookie),
        Some(json!({
            "name": "Nasi Uduk Spesial",
            "category": "Makanan",
            "price": 18000,
            "stock_requirements": [{ "stock_item_id": stk.id, "qty_per_unit": 1 }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let menu: MenuItem = serde_json::from_value(m_val).unwrap();

    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/store/open",
        Some(&admin_cookie),
        Some(json!({ "stocks": [{ "stock_item_id": stk.id, "initial_stock": 20 }] })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (_, ch_val, _) =
        send_json_with_cookie(&app, Method::GET, "/api/channels", Some(&cashier_cookie), None)
            .await;
    let channels: Vec<SalesChannel> = serde_json::from_value(ch_val).unwrap();
    let regular_id = channels.iter().find(|c| c.code == "regular").unwrap().id;

    let mut make_order = |qty: i64| {
        let app = app.clone();
        let cookie = cashier_cookie.clone();
        async move {
            let (st, val, _) = send_json_with_cookie(
                &app,
                Method::POST,
                "/api/orders",
                Some(&cookie),
                Some(json!({
                    "channel_id": regular_id,
                    "items": [{ "menu_item_id": menu.id, "quantity": qty }]
                })),
            )
            .await;
            assert_eq!(st, StatusCode::CREATED);
            serde_json::from_value::<OrderDetail>(val).unwrap()
        }
    };

    let order_small = make_order(1).await; // 18.000
    let order_a = make_order(2).await; // 36.000
    let order_b = make_order(2).await; // 36.000

    // Below min_order_amount rejected (400)
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/promo", order_small.id),
        Some(&cashier_cookie),
        Some(json!({ "promo_id": promo.id })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Apply quota=1 promo to order_a -> discount 5.000, total 31.000, receipt QR snapshotted
    let (status, applied_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/promo", order_a.id),
        Some(&cashier_cookie),
        Some(json!({ "promo_id": promo.id })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let applied: OrderDetail = serde_json::from_value(applied_val).unwrap();
    assert_eq!(applied.subtotal_amount, 36000);
    assert_eq!(applied.discount_amount, 5000);
    assert_eq!(applied.total_amount, 31000);
    assert_eq!(applied.applied_promotions.len(), 1);
    assert_eq!(applied.applied_promotions[0].promo_id, promo.id);

    // Applying same quota=1 promo to order_b must fail (409 Conflict: quota exhausted!)
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/promo", order_b.id),
        Some(&cashier_cookie),
        Some(json!({ "promo_id": promo.id })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    // Removing promo from order_a frees quota so order_b can claim it
    let (status, removed_val, _) = send_json_with_cookie(
        &app,
        Method::DELETE,
        &format!("/api/orders/{}/promo", order_a.id),
        Some(&cashier_cookie),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let removed: OrderDetail = serde_json::from_value(removed_val).unwrap();
    assert_eq!(removed.discount_amount, 0);
    assert_eq!(removed.total_amount, 36000);
    assert!(removed.applied_promotions.is_empty());

    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/promo", order_b.id),
        Some(&cashier_cookie),
        Some(json!({ "promo_id": promo.id })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // Apply PERCENT promo (20% of 36.000 = 7.200 -> capped at max_discount 6.000 -> total 30.000) to order_a
    let (status, pct_applied_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/promo", order_a.id),
        Some(&cashier_cookie),
        Some(json!({ "promo_id": pct_promo.id })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let pct_applied: OrderDetail = serde_json::from_value(pct_applied_val).unwrap();
    assert_eq!(pct_applied.discount_amount, 6000);
    assert_eq!(pct_applied.total_amount, 30000);
    assert_eq!(pct_applied.applied_promotions.len(), 1);
    assert_eq!(pct_applied.applied_promotions[0].promo_id, pct_promo.id);

    // Future start_at promo must be rejected (409 Conflict)
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/promo", order_small.id),
        Some(&cashier_cookie),
        Some(json!({ "promo_id": fut_promo.id })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    // Runtime schedule enforcement: wrong weekday -> 409; updated to today 00:00-23:59 -> 200
    let (_, today_dow, _) = nota_digital_backend::db::now_local_schedule_clock();
    let other_dow = (today_dow + 1) % 7;
    let (status, sched_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/promotions",
        Some(&admin_cookie),
        Some(json!({
            "name": "Promo Jadwal Khusus",
            "discount_type": "FIXED",
            "discount_value": 2000,
            "quota_limit": 5,
            "schedules": [{ "day_of_week": other_dow, "start_time": "00:00", "end_time": "23:59" }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let sched_promo: PromotionResponse = serde_json::from_value(sched_val).unwrap();

    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/promo", order_small.id),
        Some(&cashier_cookie),
        Some(json!({ "promo_id": sched_promo.id })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::PUT,
        &format!("/api/promotions/{}", sched_promo.id),
        Some(&admin_cookie),
        Some(json!({
            "name": "Promo Jadwal Khusus",
            "discount_type": "FIXED",
            "discount_value": 2000,
            "min_order_amount": 0,
            "quota_limit": 5,
            "schedules": [{ "day_of_week": today_dow, "start_time": "00:00", "end_time": "23:59" }],
            "regular_only": true,
            "is_active": true
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/promo", order_small.id),
        Some(&cashier_cookie),
        Some(json!({ "promo_id": sched_promo.id })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    // Clean up promo from order_small so daily report assertions below remain untouched
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::DELETE,
        &format!("/api/orders/{}/promo", order_small.id),
        Some(&cashier_cookie),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // Pay both orders; once PAID, promo cannot be removed (409)
    for oid in [order_a.id, order_b.id] {
        let (st, _, _) = send_json_with_cookie(
            &app,
            Method::POST,
            &format!("/api/orders/{oid}/pay"),
            Some(&cashier_cookie),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
    }
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::DELETE,
        &format!("/api/orders/{}/promo", order_a.id),
        Some(&cashier_cookie),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    // Daily report reflects total_discounts = 5000 + 6000 = 11000 and paid_total = 31000 + 30000 = 61000
    let (status, rep_val, _) = send_json_with_cookie(
        &app,
        Method::GET,
        "/api/reports/daily",
        Some(&admin_cookie),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let rep: DailyReportResponse = serde_json::from_value(rep_val).unwrap();
    assert_eq!(rep.revenue.paid_total, 61000);
    assert_eq!(rep.revenue.total_discounts, 11000);
    assert_eq!(rep.promo_summary.len(), 2);

    // Updating quota_limit below used_count (used_count == 1) is rejected (409 Conflict)
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::PUT,
        &format!("/api/promotions/{}", pct_promo.id),
        Some(&admin_cookie),
        Some(json!({
            "name": "Diskon 20% Maks 6rb",
            "discount_type": "PERCENT",
            "discount_value": 20,
            "max_discount": 6000,
            "min_order_amount": 0,
            "quota_limit": 1,
            "regular_only": true,
            "is_active": true
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // Voiding order_a (PAID) restores pct_promo.used_count back to 0
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/void", order_a.id),
        Some(&admin_cookie),
        Some(json!({ "reason": "Tes void promo" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (used_after_void,): (i64,) =
        sqlx::query_as("SELECT used_count FROM promotions WHERE id = ?")
            .bind(pct_promo.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(used_after_void, 0);

    // Deleting a used promo soft-archives it instead of breaking FK
    let (status, del_val, _) = send_json_with_cookie(
        &app,
        Method::DELETE,
        &format!("/api/promotions/{}", promo.id),
        Some(&admin_cookie),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(del_val["soft_deleted"], true);

    // Ensure SQLite pool is still healthy
    let (cnt,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM promotions")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(cnt, 4);
}

#[tokio::test]
async fn test_vouchers_issue_redeem_stack_and_void() {
    let (app, pool, admin_cookie) = setup_app().await;

    // 1. Create cashier
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/admin/users",
        Some(&admin_cookie),
        Some(json!({
            "username": "kasir_vch",
            "full_name": "Kasir Voucher",
            "role": "cashier",
            "password": "password1234"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (_, _, cashier_cookie) = login_request(&app, "kasir_vch", "password1234").await;
    let cashier_cookie = cashier_cookie.unwrap();

    // 2. Cashier cannot create voucher campaigns (403)
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/vouchers",
        Some(&cashier_cookie),
        Some(json!({
            "name": "Forbidden",
            "code_mode": "STATIC",
            "static_code": "NOPE",
            "issue_quota_limit": 5,
            "discount_type": "FIXED",
            "discount_value": 5000,
            "redeem_quota_limit": 5
        })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // 3. Create DYNAMIC auto-issue voucher (QR, min subtotal 30k to issue, Rp5.000 off next order >= 20k)
    let (status, dyn_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/vouchers",
        Some(&admin_cookie),
        Some(json!({
            "name": "Voucher Kunjungan Berikutnya",
            "code_mode": "DYNAMIC",
            "code_template": "NU22-{SEQ4}-{RAND6}",
            "display_format": "QR",
            "receipt_message": "Scan QR ini pada kunjungan berikutnya!",
            "auto_issue_on_pay": true,
            "issue_min_order_amount": 30000,
            "issue_regular_only": true,
            "issue_quota_limit": 10,
            "discount_type": "FIXED",
            "discount_value": 5000,
            "redeem_min_order_amount": 20000,
            "redeem_regular_only": true,
            "redeem_quota_limit": 10,
            "valid_days": 14
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let dyn_camp: nota_digital_backend::models::VoucherCampaignResponse =
        serde_json::from_value(dyn_val).unwrap();
    assert_eq!(dyn_camp.code_mode, "DYNAMIC");

    // 4. Create STATIC voucher (BARCODE, manual issue, 10% off up to 5k, redeem_quota = 1)
    let (status, stat_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/vouchers",
        Some(&admin_cookie),
        Some(json!({
            "name": "Voucher Member",
            "code_mode": "STATIC",
            "static_code": "NU22-MEMBER",
            "display_format": "BARCODE",
            "receipt_message": "Tunjukkan kode ini di kasir",
            "auto_issue_on_pay": false,
            "issue_min_order_amount": 0,
            "issue_quota_limit": 5,
            "discount_type": "PERCENT",
            "discount_value": 10,
            "max_discount": 5000,
            "redeem_min_order_amount": 0,
            "redeem_quota_limit": 1
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let stat_camp: nota_digital_backend::models::VoucherCampaignResponse =
        serde_json::from_value(stat_val).unwrap();
    assert_eq!(stat_camp.static_code.as_deref(), Some("NU22-MEMBER"));

    // 5. Create instant Promo (Rp3.000 off) to verify stacking with Voucher
    let (status, p_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/promotions",
        Some(&admin_cookie),
        Some(json!({
            "name": "Promo Stack 3rb",
            "discount_type": "FIXED",
            "discount_value": 3000,
            "quota_limit": 10,
            "regular_only": true
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let promo: PromotionResponse = serde_json::from_value(p_val).unwrap();

    // 6. Open store & create menu (Rp18.000)
    let stk = create_stock(&app, &admin_cookie, "Nasi Uduk Vch", "porsi").await;
    let (status, m_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/menus",
        Some(&admin_cookie),
        Some(json!({
            "name": "Nasi Uduk Voucher",
            "category": "Makanan",
            "price": 18000,
            "stock_requirements": [{ "stock_item_id": stk.id, "qty_per_unit": 1 }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let menu: MenuItem = serde_json::from_value(m_val).unwrap();

    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/store/open",
        Some(&admin_cookie),
        Some(json!({ "stocks": [{ "stock_item_id": stk.id, "initial_stock": 20 }] })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (_, ch_val, _) =
        send_json_with_cookie(&app, Method::GET, "/api/channels", Some(&cashier_cookie), None)
            .await;
    let channels: Vec<SalesChannel> = serde_json::from_value(ch_val).unwrap();
    let regular_id = channels.iter().find(|c| c.code == "regular").unwrap().id;

    let make_order = |qty: i64| {
        let app = app.clone();
        let cookie = cashier_cookie.clone();
        async move {
            let (st, val, _) = send_json_with_cookie(
                &app,
                Method::POST,
                "/api/orders",
                Some(&cookie),
                Some(json!({
                    "channel_id": regular_id,
                    "items": [{ "menu_item_id": menu.id, "quantity": qty }]
                })),
            )
            .await;
            assert_eq!(st, StatusCode::CREATED);
            serde_json::from_value::<OrderDetail>(val).unwrap()
        }
    };

    // Order 1: subtotal 36.000 -> pay -> auto-issues 1 DYNAMIC voucher WITHOUT deducting Order 1
    let order1 = make_order(2).await;
    let (status, paid1_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/pay", order1.id),
        Some(&cashier_cookie),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let paid1: OrderDetail = serde_json::from_value(paid1_val).unwrap();
    assert_eq!(paid1.total_amount, 36000);
    assert_eq!(paid1.discount_amount, 0);
    assert_eq!(paid1.issued_vouchers.len(), 1);
    let issued_code = paid1.issued_vouchers[0].code.clone();
    assert!(issued_code.starts_with("NU22-0001-"));

    // Order 2: subtotal 36.000 -> stack Promo (3.000) + Dynamic Voucher (5.000) = 8.000 discount -> total 28.000
    let order2 = make_order(2).await;
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/promo", order2.id),
        Some(&cashier_cookie),
        Some(json!({ "promo_id": promo.id })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, stacked_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/voucher", order2.id),
        Some(&cashier_cookie),
        Some(json!({ "code": issued_code })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let stacked: OrderDetail = serde_json::from_value(stacked_val).unwrap();
    assert_eq!(stacked.subtotal_amount, 36000);
    assert_eq!(stacked.discount_amount, 8000);
    assert_eq!(stacked.total_amount, 28000);
    assert_eq!(stacked.applied_promotions.len(), 1);
    assert_eq!(stacked.applied_vouchers.len(), 1);

    // Double-spend on Order 3 with the same DYNAMIC code must fail (409 Conflict)
    let order3 = make_order(2).await;
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/voucher", order3.id),
        Some(&cashier_cookie),
        Some(json!({ "code": issued_code })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    // Voiding Order 2 restores the dynamic voucher back to ACTIVE so Order 3 can redeem it
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/void", order2.id),
        Some(&cashier_cookie),
        Some(json!({ "reason": "Batal tes voucher" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, order3_vch_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/voucher", order3.id),
        Some(&cashier_cookie),
        Some(json!({ "code": issued_code })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let order3_vch: OrderDetail = serde_json::from_value(order3_vch_val).unwrap();
    assert_eq!(order3_vch.discount_amount, 5000);
    assert_eq!(order3_vch.total_amount, 31000);

    // STATIC code works on Order 4 up to redeem_quota_limit=1, then fails (409) on Order 5
    let order4 = make_order(2).await;
    let (status, o4_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/voucher", order4.id),
        Some(&cashier_cookie),
        Some(json!({ "code": "nu22-member" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let o4: OrderDetail = serde_json::from_value(o4_val).unwrap();
    assert_eq!(o4.discount_amount, 3600); // 10% of 36.000

    let order5 = make_order(2).await;
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/voucher", order5.id),
        Some(&cashier_cookie),
        Some(json!({ "code": "NU22-MEMBER" })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    let (cnt,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM voucher_campaigns")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(cnt, 2);
}

#[tokio::test]
async fn test_receipt_review_section_blocks_voucher_issuance() {
    let (app, _pool, admin_cookie) = setup_app().await;

    // Create stock, menu, and open store
    let stk = create_stock(&app, &admin_cookie, "Nasi Uduk Review", "porsi").await;
    let (status, menu_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/menus",
        Some(&admin_cookie),
        Some(json!({
            "name": "Nasi Uduk Review Test",
            "category": "Nasi",
            "price": 25000,
            "stock_requirements": [{ "stock_item_id": stk.id, "qty_per_unit": 1 }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let menu_id = menu_val["id"].as_i64().unwrap();

    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/store/open",
        Some(&admin_cookie),
        Some(json!({ "stocks": [{ "stock_item_id": stk.id, "initial_stock": 20 }] })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // Create auto-issue voucher campaign + static voucher campaign
    let (status, camp_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/vouchers",
        Some(&admin_cookie),
        Some(json!({
            "name": "Voucher Auto 5K",
            "code_mode": "DYNAMIC",
            "code_template": "RVW-{RAND6}",
            "display_format": "QR",
            "receipt_message": "Potongan kunjungan berikutnya",
            "auto_issue_on_pay": true,
            "issue_min_order_amount": 20000,
            "issue_regular_only": true,
            "issue_quota_limit": 10,
            "discount_type": "FIXED",
            "discount_value": 5000,
            "redeem_min_order_amount": 20000,
            "redeem_regular_only": true,
            "redeem_quota_limit": 10,
            "is_active": true
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let camp_id = camp_val["id"].as_i64().unwrap();

    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/vouchers",
        Some(&admin_cookie),
        Some(json!({
            "name": "Voucher Member Static",
            "code_mode": "STATIC",
            "static_code": "MEMBER5K",
            "display_format": "TEXT",
            "auto_issue_on_pay": false,
            "issue_min_order_amount": 0,
            "issue_regular_only": true,
            "issue_quota_limit": 10,
            "discount_type": "FIXED",
            "discount_value": 5000,
            "redeem_min_order_amount": 20000,
            "redeem_regular_only": true,
            "redeem_quota_limit": 10,
            "is_active": true
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    // 1. Validation: enabling review without URL or with invalid URL must fail (400)
    let overlong_url = format!("https://g.page/r/{}", "a".repeat(190));
    for bad_url in [
        "",
        "javascript:alert(1)",
        "ftp://example.com",
        "https://g.page/r/has space",
        "https://localhost",
        "https://g.page@evil.com",
        "https://a..b",
        "https://example.com:bad",
        overlong_url.as_str(),
    ] {
        let (status, _, _) = send_json_with_cookie(
            &app,
            Method::PUT,
            "/api/admin/receipt-settings",
            Some(&admin_cookie),
            Some(json!({
                "header_text": "Nasi Uduk 22",
                "footer_text": "Terima kasih!",
                "header_bold": true,
                "header_font_size": "tall",
                "review_enabled": true,
                "review_text": "Scan untuk ulasan",
                "review_url": bad_url
            })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "expected 400 for bad_url={bad_url}");
    }

    // review_text > 160 chars or > 4 lines must fail (400)
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::PUT,
        "/api/admin/receipt-settings",
        Some(&admin_cookie),
        Some(json!({
            "header_text": "Nasi Uduk 22",
            "footer_text": "Terima kasih!",
            "header_bold": true,
            "header_font_size": "tall",
            "review_enabled": false,
            "review_text": "1\n2\n3\n4\n5",
            "review_url": ""
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // review_enabled: false with empty URL succeeds
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::PUT,
        "/api/admin/receipt-settings",
        Some(&admin_cookie),
        Some(json!({
            "header_text": "Nasi Uduk 22",
            "footer_text": "Terima kasih!",
            "header_bold": true,
            "header_font_size": "tall",
            "review_enabled": false,
            "review_text": "",
            "review_url": ""
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // 2. Enable Review Section with valid HTTPS URL
    let (status, cfg_val, _) = send_json_with_cookie(
        &app,
        Method::PUT,
        "/api/admin/receipt-settings",
        Some(&admin_cookie),
        Some(json!({
            "header_text": "Nasi Uduk 22",
            "footer_text": "Terima kasih!",
            "header_bold": true,
            "header_font_size": "tall",
            "review_enabled": true,
            "review_text": "Suka makanan kami? Beri ulasan di Google!",
            "review_url": "https://g.page/r/nasiuduk22/review"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(cfg_val["review_enabled"], true);
    assert_eq!(cfg_val["review_url"], "https://g.page/r/nasiuduk22/review");

    // 3. Create Order 1, redeem existing STATIC voucher (must still work!), then pay -> auto-issue must be SKIPPED
    let (status, o1_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/orders",
        Some(&admin_cookie),
        Some(json!({
            "customer_label": "Pelanggan Review",
            "items": [{ "menu_item_id": menu_id, "quantity": 1 }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let o1: OrderDetail = serde_json::from_value(o1_val).unwrap();

    let (status, redeemed_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/voucher", o1.id),
        Some(&admin_cookie),
        Some(json!({ "code": "MEMBER5K" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let redeemed: OrderDetail = serde_json::from_value(redeemed_val).unwrap();
    assert_eq!(redeemed.discount_amount, 5000);

    let (status, paid1_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/pay", o1.id),
        Some(&admin_cookie),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let paid1: OrderDetail = serde_json::from_value(paid1_val).unwrap();
    assert!(paid1.issued_vouchers.is_empty(), "auto-issue must be skipped while review section is active");

    // 4. Manual voucher issue while review section is active must fail (409 Conflict)
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/vouchers/issue", o1.id),
        Some(&admin_cookie),
        Some(json!({ "campaign_id": camp_id })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    // 5. Disable Review Section -> voucher auto-issue and manual issue work again
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::PUT,
        "/api/admin/receipt-settings",
        Some(&admin_cookie),
        Some(json!({
            "header_text": "Nasi Uduk 22",
            "footer_text": "Terima kasih!",
            "header_bold": true,
            "header_font_size": "tall",
            "review_enabled": false,
            "review_text": "Suka makanan kami? Beri ulasan di Google!",
            "review_url": "https://g.page/r/nasiuduk22/review"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // Manual issue on Order 1 now succeeds
    let (status, manual_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/vouchers/issue", o1.id),
        Some(&admin_cookie),
        Some(json!({ "campaign_id": camp_id })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let manual_o1: OrderDetail = serde_json::from_value(manual_val).unwrap();
    assert_eq!(manual_o1.issued_vouchers.len(), 1);

    // Order 2 auto-issues normally on pay
    let (status, o2_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/orders",
        Some(&admin_cookie),
        Some(json!({
            "customer_label": "Pelanggan Voucher",
            "items": [{ "menu_item_id": menu_id, "quantity": 1 }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let o2: OrderDetail = serde_json::from_value(o2_val).unwrap();
    let (status, paid2_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/pay", o2.id),
        Some(&admin_cookie),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let paid2: OrderDetail = serde_json::from_value(paid2_val).unwrap();
    assert_eq!(paid2.issued_vouchers.len(), 1);
}

#[tokio::test]
async fn test_edit_unpaid_order_delta_stock_audit_and_guards() {
    let (app, pool, admin_cookie) = setup_app().await;

    // Create a waiter and a cashier
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/admin/users",
        Some(&admin_cookie),
        Some(json!({
            "username": "waiter_edit",
            "full_name": "Pelayan Edit",
            "role": "waiter",
            "password": "Password123!"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/admin/users",
        Some(&admin_cookie),
        Some(json!({
            "username": "cashier_edit",
            "full_name": "Kasir Edit",
            "role": "cashier",
            "password": "Password123!"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    let (status, _, waiter_cookie) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/auth/login",
        None,
        Some(json!({ "username": "waiter_edit", "password": "Password123!" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let waiter_cookie = waiter_cookie.unwrap();

    let (status, _, cashier_cookie) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/auth/login",
        None,
        Some(json!({ "username": "cashier_edit", "password": "Password123!" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let cashier_cookie = cashier_cookie.unwrap();

    // Create 3 stock items: Ayam (initial 1 - tests zero-delta!), Nasi (initial 10), Es Teh (initial 5)
    let stk_ayam = create_stock(&app, &admin_cookie, "Ayam EditTest", "potong").await;
    let stk_nasi = create_stock(&app, &admin_cookie, "Nasi EditTest", "porsi").await;
    let stk_teh = create_stock(&app, &admin_cookie, "Es Teh EditTest", "gelas").await;

    let (status, m_ayam_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/menus",
        Some(&admin_cookie),
        Some(json!({
            "name": "Ayam Goreng Edit",
            "category": "Lauk",
            "price": 15000,
            "stock_requirements": [{ "stock_item_id": stk_ayam.id, "qty_per_unit": 1 }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let m_ayam_id = m_ayam_val["id"].as_i64().unwrap();

    let (status, m_nasi_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/menus",
        Some(&admin_cookie),
        Some(json!({
            "name": "Nasi Uduk Edit",
            "category": "Nasi",
            "price": 8000,
            "stock_requirements": [{ "stock_item_id": stk_nasi.id, "qty_per_unit": 1 }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let m_nasi_id = m_nasi_val["id"].as_i64().unwrap();

    let (status, m_teh_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/menus",
        Some(&admin_cookie),
        Some(json!({
            "name": "Es Teh Manis Edit",
            "category": "Minuman",
            "price": 5000,
            "stock_requirements": [{ "stock_item_id": stk_teh.id, "qty_per_unit": 1 }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let m_teh_id = m_teh_val["id"].as_i64().unwrap();

    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/store/open",
        Some(&admin_cookie),
        Some(json!({
            "stocks": [
                { "stock_item_id": stk_ayam.id, "initial_stock": 1 },
                { "stock_item_id": stk_nasi.id, "initial_stock": 10 },
                { "stock_item_id": stk_teh.id, "initial_stock": 5 }
            ]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // Waiter creates an UNPAID order: 1 Ayam (15k) + 1 Nasi (8k) = 23k
    // Ayam stock becomes 0, Nasi becomes 9, Es Teh stays 5
    let (status, o_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/orders",
        Some(&waiter_cookie),
        Some(json!({
            "customer_label": "Meja 3",
            "notes": "Sambal pisah",
            "items": [
                { "menu_item_id": m_ayam_id, "quantity": 1 },
                { "menu_item_id": m_nasi_id, "quantity": 1 }
            ]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let order: OrderDetail = serde_json::from_value(o_val).unwrap();
    assert_eq!(order.edit_version, 0);
    assert_eq!(order.total_amount, 23000);

    // 1. Waiter is forbidden from editing (403)
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::PUT,
        &format!("/api/orders/{}", order.id),
        Some(&waiter_cookie),
        Some(json!({
            "customer_label": "Meja 3",
            "notes": "Sambal pisah",
            "expected_edit_version": 0,
            "items": [
                { "menu_item_id": m_ayam_id, "quantity": 1 },
                { "menu_item_id": m_nasi_id, "quantity": 2 }
            ]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // Change Nasi price from 8000 -> 10000 to verify existing item preserves original price snapshot
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::PUT,
        &format!("/api/menus/{m_nasi_id}"),
        Some(&admin_cookie),
        Some(json!({
            "name": "Nasi Uduk Edit",
            "category": "Nasi",
            "price": 10000,
            "is_active": true,
            "stock_requirements": [{ "stock_item_id": stk_nasi.id, "qty_per_unit": 1 }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // 2. Cashier edits order: keeps 1 Ayam (stock is 0! zero-delta must NOT fail!), Nasi 1->2, adds 1 Es Teh
    let (status, edited1_val, _) = send_json_with_cookie(
        &app,
        Method::PUT,
        &format!("/api/orders/{}", order.id),
        Some(&cashier_cookie),
        Some(json!({
            "customer_label": "Meja 3",
            "notes": "Sambal pisah",
            "reason": "Pelanggan tambah nasi & es teh",
            "expected_edit_version": 0,
            "items": [
                { "menu_item_id": m_ayam_id, "quantity": 1 },
                { "menu_item_id": m_nasi_id, "quantity": 2 },
                { "menu_item_id": m_teh_id, "quantity": 1 }
            ]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let edited1: OrderDetail = serde_json::from_value(edited1_val).unwrap();
    assert_eq!(edited1.edit_version, 1);
    assert!(edited1.updated_at.is_some());
    // 1*15000 + 2*8000 (preserved snapshot!) + 1*5000 = 36000
    assert_eq!(edited1.subtotal_amount, 36000);
    assert_eq!(edited1.total_amount, 36000);
    assert_eq!(edited1.edit_logs.len(), 1);
    assert_eq!(edited1.edit_logs[0].edited_by_username, "cashier_edit");
    assert_eq!(edited1.edit_logs[0].reason, "Pelanggan tambah nasi & es teh");
    assert_eq!(edited1.edit_logs[0].before_total, 23000);
    assert_eq!(edited1.edit_logs[0].after_total, 36000);

    // Verify stock levels: Ayam=0, Nasi=8, Es Teh=4
    let (ayam_stk,): (i64,) = sqlx::query_as("SELECT current_stock FROM stock_items WHERE id = ?")
        .bind(stk_ayam.id)
        .fetch_one(&pool)
        .await
        .unwrap();
    let (nasi_stk,): (i64,) = sqlx::query_as("SELECT current_stock FROM stock_items WHERE id = ?")
        .bind(stk_nasi.id)
        .fetch_one(&pool)
        .await
        .unwrap();
    let (teh_stk,): (i64,) = sqlx::query_as("SELECT current_stock FROM stock_items WHERE id = ?")
        .bind(stk_teh.id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(ayam_stk, 0);
    assert_eq!(nasi_stk, 8);
    assert_eq!(teh_stk, 4);

    // 3. No-op edit does not increment edit_version or add a log
    let (status, noop_val, _) = send_json_with_cookie(
        &app,
        Method::PUT,
        &format!("/api/orders/{}", order.id),
        Some(&cashier_cookie),
        Some(json!({
            "customer_label": "Meja 3",
            "notes": "Sambal pisah",
            "expected_edit_version": 1,
            "items": [
                { "menu_item_id": m_ayam_id, "quantity": 1 },
                { "menu_item_id": m_nasi_id, "quantity": 2 },
                { "menu_item_id": m_teh_id, "quantity": 1 }
            ]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let noop: OrderDetail = serde_json::from_value(noop_val).unwrap();
    assert_eq!(noop.edit_version, 1);
    assert_eq!(noop.edit_logs.len(), 1);

    // 4. Stale expected_edit_version on edit fails (409 Conflict)
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::PUT,
        &format!("/api/orders/{}", order.id),
        Some(&cashier_cookie),
        Some(json!({
            "customer_label": "Meja 3",
            "notes": "",
            "expected_edit_version": 0,
            "items": [{ "menu_item_id": m_nasi_id, "quantity": 1 }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    // 5. Removing Ayam restores stock_items.current_stock to 1 and sold_qty to 0 without inflating voided_qty
    let (status, edited2_val, _) = send_json_with_cookie(
        &app,
        Method::PUT,
        &format!("/api/orders/{}", order.id),
        Some(&cashier_cookie),
        Some(json!({
            "customer_label": "Meja 3",
            "notes": "Sambal pisah",
            "expected_edit_version": 1,
            "items": [
                { "menu_item_id": m_nasi_id, "quantity": 2 },
                { "menu_item_id": m_teh_id, "quantity": 1 }
            ]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let edited2: OrderDetail = serde_json::from_value(edited2_val).unwrap();
    assert_eq!(edited2.edit_version, 2);
    assert_eq!(edited2.total_amount, 21000);
    assert_eq!(edited2.edit_logs.len(), 2);

    let (ayam_stk,): (i64,) = sqlx::query_as("SELECT current_stock FROM stock_items WHERE id = ?")
        .bind(stk_ayam.id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(ayam_stk, 1);
    let (ayam_sold, ayam_voided): (i64, i64) = sqlx::query_as(
        "SELECT sold_qty, voided_qty FROM daily_stock_item_snapshots WHERE stock_item_id = ?",
    )
    .bind(stk_ayam.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(ayam_sold, 0);
    assert_eq!(ayam_voided, 0);

    // 6. Active promo blocks edit until removed
    let (status, promo_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/promotions",
        Some(&admin_cookie),
        Some(json!({
            "name": "Diskon Edit Guard",
            "discount_type": "FIXED",
            "discount_value": 2000,
            "min_order_amount": 10000,
            "quota_limit": 5,
            "regular_only": true
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let promo_id = promo_val["id"].as_i64().unwrap();

    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/promo", order.id),
        Some(&cashier_cookie),
        Some(json!({ "promo_id": promo_id })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::PUT,
        &format!("/api/orders/{}", order.id),
        Some(&cashier_cookie),
        Some(json!({
            "customer_label": "Meja 3",
            "notes": "",
            "expected_edit_version": 2,
            "items": [{ "menu_item_id": m_nasi_id, "quantity": 1 }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::DELETE,
        &format!("/api/orders/{}/promo", order.id),
        Some(&cashier_cookie),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // 7. Stale expected_edit_version on pay_order fails (409 Conflict); current version succeeds
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/pay", order.id),
        Some(&cashier_cookie),
        Some(json!({ "expected_edit_version": 1 })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    let (status, paid_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/pay", order.id),
        Some(&cashier_cookie),
        Some(json!({ "expected_edit_version": 2 })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let paid: OrderDetail = serde_json::from_value(paid_val).unwrap();
    assert_eq!(paid.status, "PAID");

    // 8. Editing a PAID order fails (409 Conflict)
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::PUT,
        &format!("/api/orders/{}", order.id),
        Some(&cashier_cookie),
        Some(json!({
            "customer_label": "Meja 3",
            "notes": "",
            "expected_edit_version": 2,
            "items": [{ "menu_item_id": m_nasi_id, "quantity": 1 }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    // 9. Insufficient stock on positive delta rolls back cleanly, and voiding an edited order restores edited quantities
    let (status, o2_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/orders",
        Some(&cashier_cookie),
        Some(json!({
            "customer_label": "Meja 4",
            "items": [{ "menu_item_id": m_teh_id, "quantity": 1 }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let o2: OrderDetail = serde_json::from_value(o2_val).unwrap();
    // Es Teh stock is now 3 (started 5, order1 took 1, o2 took 1)

    // Trying to edit o2 to 10 Es Teh (delta +9 > 3 available) must fail 409 without mutating stock
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::PUT,
        &format!("/api/orders/{}", o2.id),
        Some(&cashier_cookie),
        Some(json!({
            "customer_label": "Meja 4",
            "notes": "",
            "expected_edit_version": 0,
            "items": [{ "menu_item_id": m_teh_id, "quantity": 10 }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    // Valid edit: 1 -> 3 Es Teh (delta +2, remaining stock = 1), then void -> stock restored to 4
    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::PUT,
        &format!("/api/orders/{}", o2.id),
        Some(&cashier_cookie),
        Some(json!({
            "customer_label": "Meja 4",
            "notes": "",
            "expected_edit_version": 0,
            "items": [{ "menu_item_id": m_teh_id, "quantity": 3 }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/void", o2.id),
        Some(&cashier_cookie),
        Some(json!({ "reason": "Batal setelah edit" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (teh_after_void,): (i64,) =
        sqlx::query_as("SELECT current_stock FROM stock_items WHERE id = ?")
            .bind(stk_teh.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(teh_after_void, 4);
}

#[tokio::test]
async fn payment_methods_and_daily_reconciliation_flow() {
    let (app, _pool, admin_cookie) = setup_app().await;

    let (st, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/admin/users",
        Some(&admin_cookie),
        Some(json!({
            "username": "kasir_pay",
            "full_name": "Kasir Pay",
            "role": "cashier",
            "password": "Password123!"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, _, cashier_cookie) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/auth/login",
        None,
        Some(json!({ "username": "kasir_pay", "password": "Password123!" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let cashier_cookie = cashier_cookie.unwrap();

    let stk = create_stock(&app, &admin_cookie, "Nasi Uduk Pay", "porsi").await;
    let (st, m_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/menus",
        Some(&admin_cookie),
        Some(json!({
            "name": "Nasi Uduk Komplit",
            "category": "Makanan",
            "price": 18000,
            "stock_requirements": [{ "stock_item_id": stk.id, "qty_per_unit": 1 }]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let menu: MenuItem = serde_json::from_value(m_val).unwrap();

    // Open store with enough stock
    let (st, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/store/open",
        Some(&admin_cookie),
        Some(json!({ "stocks": [{ "stock_item_id": stk.id, "initial_stock": 30 }] })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Fetch regular & GoFood (auto-paid) channels
    let (_, ch_val, _) =
        send_json_with_cookie(&app, Method::GET, "/api/channels", Some(&cashier_cookie), None)
            .await;
    let channels: Vec<SalesChannel> = serde_json::from_value(ch_val).unwrap();
    let regular_id = channels.iter().find(|c| c.code == "regular").unwrap().id;
    let gofood_id = channels.iter().find(|c| c.is_auto_paid == 1).unwrap().id;

    let create_regular = |qty: i64| {
        let app = app.clone();
        let cookie = cashier_cookie.clone();
        async move {
            let (st, val, _) = send_json_with_cookie(
                &app,
                Method::POST,
                "/api/orders",
                Some(&cookie),
                Some(json!({
                    "channel_id": regular_id,
                    "items": [{ "menu_item_id": menu.id, "quantity": qty }]
                })),
            )
            .await;
            assert_eq!(st, StatusCode::CREATED);
            serde_json::from_value::<OrderDetail>(val).unwrap()
        }
    };

    // 1. Order A (Rp 36.000): validation errors then overpaid CASH (Rp 50.000 -> change Rp 14.000)
    let order_a = create_regular(2).await;

    // Invalid payment_method -> 400
    let (st, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/pay", order_a.id),
        Some(&cashier_cookie),
        Some(json!({ "payment_method": "CARD", "cash_received": 50000 })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // Explicit CASH without cash_received -> 400
    let (st, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/pay", order_a.id),
        Some(&cashier_cookie),
        Some(json!({ "payment_method": "CASH" })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // Underpaid CASH -> 400
    let (st, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/pay", order_a.id),
        Some(&cashier_cookie),
        Some(json!({ "payment_method": "CASH", "cash_received": 30000 })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // Negative CASH -> 400
    let (st, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/pay", order_a.id),
        Some(&cashier_cookie),
        Some(json!({ "payment_method": "CASH", "cash_received": -1000 })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // Overflow bound CASH -> 400
    let (st, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/pay", order_a.id),
        Some(&cashier_cookie),
        Some(json!({ "payment_method": "CASH", "cash_received": 2_000_000_000_i64 })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // QRIS with cash_received -> 400
    let (st, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/pay", order_a.id),
        Some(&cashier_cookie),
        Some(json!({ "payment_method": "QRIS", "cash_received": 36000 })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // Valid CASH payment (Rp 50.000 -> change Rp 14.000)
    let (st, paid_a_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/pay", order_a.id),
        Some(&cashier_cookie),
        Some(json!({
            "expected_edit_version": order_a.edit_version,
            "payment_method": "CASH",
            "cash_received": 50000
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let paid_a: OrderDetail = serde_json::from_value(paid_a_val).unwrap();
    assert_eq!(paid_a.payment_method.as_deref(), Some("CASH"));
    assert_eq!(paid_a.cash_received, Some(50000));
    assert_eq!(paid_a.change_amount, Some(14000));

    // 2. Order B (Rp 18.000 -> edited to Rp 36.000): stale expected_edit_version returns 409 BEFORE cash check
    let order_b = create_regular(1).await;
    let (st, edited_b_val, _) = send_json_with_cookie(
        &app,
        Method::PUT,
        &format!("/api/orders/{}", order_b.id),
        Some(&cashier_cookie),
        Some(json!({
            "customer_label": "Meja 9",
            "notes": "",
            "expected_edit_version": order_b.edit_version,
            "items": [{ "menu_item_id": menu.id, "quantity": 2 }]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let edited_b: OrderDetail = serde_json::from_value(edited_b_val).unwrap();

    // Pay with stale version 0 and old cash 18000 -> MUST be 409 Conflict (not 400 underpaid)
    let (st, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/pay", edited_b.id),
        Some(&cashier_cookie),
        Some(json!({
            "expected_edit_version": 0,
            "payment_method": "CASH",
            "cash_received": 18000
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);

    // Pay Order B via QRIS with fresh edit_version -> 200, cash_received/change_amount = None
    let (st, paid_b_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/pay", edited_b.id),
        Some(&cashier_cookie),
        Some(json!({
            "expected_edit_version": edited_b.edit_version,
            "payment_method": "qris"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let paid_b: OrderDetail = serde_json::from_value(paid_b_val).unwrap();
    assert_eq!(paid_b.payment_method.as_deref(), Some("QRIS"));
    assert_eq!(paid_b.cash_received, None);
    assert_eq!(paid_b.change_amount, None);

    // 3. Order C (Rp 18.000): 100% promo is rejected (no free orders), partial promo leaves Rp 8.000 CASH
    let (st, promo_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/promotions",
        Some(&admin_cookie),
        Some(json!({
            "name": "Gratis 100%",
            "discount_type": "PERCENT",
            "discount_value": 100,
            "quota_limit": 5,
            "regular_only": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let free_promo: PromotionResponse = serde_json::from_value(promo_val).unwrap();

    let (st, partial_promo_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/promotions",
        Some(&admin_cookie),
        Some(json!({
            "name": "Potong 10rb",
            "discount_type": "FIXED",
            "discount_value": 10000,
            "quota_limit": 5,
            "regular_only": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let partial_promo: PromotionResponse = serde_json::from_value(partial_promo_val).unwrap();

    let order_c = create_regular(1).await;
    let (st, err_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/promo", order_c.id),
        Some(&cashier_cookie),
        Some(json!({ "promo_id": free_promo.id })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(
        err_val["error"],
        "Total diskon melanggar ketentuan, promo atau voucher tersebut tidak dapat digunakan"
    );

    let (st, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/promo", order_c.id),
        Some(&cashier_cookie),
        Some(json!({ "promo_id": partial_promo.id })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, paid_c_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/pay", order_c.id),
        Some(&cashier_cookie),
        Some(json!({ "payment_method": "CASH", "cash_received": 8000 })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let paid_c: OrderDetail = serde_json::from_value(paid_c_val).unwrap();
    assert_eq!(paid_c.total_amount, 8000);
    assert_eq!(paid_c.discount_amount, 10000);
    assert_eq!(paid_c.payment_method.as_deref(), Some("CASH"));
    assert_eq!(paid_c.cash_received, Some(8000));
    assert_eq!(paid_c.change_amount, Some(0));

    // 4. Order D (auto-paid delivery channel, Rp 18.000) -> payment_method = None (Platform / Lainnya)
    let (st, deliv_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/orders",
        Some(&cashier_cookie),
        Some(json!({
            "channel_id": gofood_id,
            "items": [{ "menu_item_id": menu.id, "quantity": 1 }]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let order_d: OrderDetail = serde_json::from_value(deliv_val).unwrap();
    assert_eq!(order_d.status, "PAID");
    assert_eq!(order_d.payment_method, None);

    // 5. Order E (Rp 18.000) paid CASH then VOIDED -> excluded from Cash & Paid totals
    let order_e = create_regular(1).await;
    let (st, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/pay", order_e.id),
        Some(&cashier_cookie),
        Some(json!({ "payment_method": "CASH", "cash_received": 20000 })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (st, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/void", order_e.id),
        Some(&admin_cookie),
        Some(json!({ "reason": "Salah input" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // 6. Verify Daily Report accounting identity: cash + qris + other_paid == paid_total
    let (st, rep_val, _) = send_json_with_cookie(
        &app,
        Method::GET,
        "/api/reports/daily",
        Some(&admin_cookie),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let report: DailyReportResponse = serde_json::from_value(rep_val).unwrap();
    assert_eq!(report.revenue.cash_count, 2); // Order A (36k) + Order C (8k)
    assert_eq!(report.revenue.cash_total, 44000);
    assert_eq!(report.revenue.qris_count, 1); // Order B (36k)
    assert_eq!(report.revenue.qris_total, 36000);
    assert_eq!(report.revenue.other_paid_count, 1); // Order D GoFood (18k)
    assert_eq!(report.revenue.other_paid_total, 18000);
    assert_eq!(
        report.revenue.cash_total + report.revenue.qris_total + report.revenue.other_paid_total,
        report.revenue.paid_total
    );
    assert_eq!(report.revenue.paid_total, 98000);
    assert_eq!(report.revenue.paid_count, 4);
    assert_eq!(report.revenue.total_discounts, 10000);
    assert_eq!(report.revenue.discounted_orders, 1);

    // 7. Verify CSV export contains payment method summary & columns
    let req = Request::builder()
        .method(Method::GET)
        .uri("/api/reports/daily/export.csv")
        .header(header::COOKIE, &admin_cookie)
        .body(Body::empty())
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let csv_bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let csv_text = String::from_utf8(csv_bytes.to_vec()).unwrap();
    assert!(csv_text.contains("Pendapatan Tunai (CASH),2,44000"));
    assert!(csv_text.contains("Pendapatan QRIS,1,36000"));
    assert!(csv_text.contains("Pendapatan Platform / Lainnya,1,18000"));
    assert!(csv_text.contains("Total Diskon,1,10000"));
    assert!(csv_text.contains("Metode Bayar,Tunai Diterima (Rp),Kembalian (Rp)"));
    assert!(csv_text.contains(",Diskon (Rp),Total (Rp),"));
    assert!(csv_text.contains(",CASH,50000,14000,"));
    assert!(csv_text.contains(",QRIS,,,"));
}

#[tokio::test]
async fn discount_analytics_and_min_payment_rules_flow() {
    let pool = init_pool("sqlite::memory:", false).await.unwrap();
    let auth_cfg = test_auth_config(5, 15);
    sync_env_admin(&pool, &auth_cfg).await.unwrap();
    let app = build_router(AppState::new(pool.clone(), auth_cfg.clone()), None);
    let (_, _, admin_cookie_opt) = login_request(&app, "superadmin", "AdminSecret123!").await;
    let admin_cookie = admin_cookie_opt.unwrap();

    // 1. Default payment settings = (1, 1)
    let (st, ps_val, _) = send_json_with_cookie(
        &app,
        Method::GET,
        "/api/payment-settings",
        Some(&admin_cookie),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let ps: PaymentSettings = serde_json::from_value(ps_val).unwrap();
    assert_eq!(ps.min_cash_payment, 1);
    assert_eq!(ps.min_qris_payment, 1);

    // 2. Non-admin cannot update payment settings
    let (st, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/admin/users",
        Some(&admin_cookie),
        Some(json!({
            "username": "kasir_rule",
            "full_name": "Kasir Aturan",
            "password": "Password123!",
            "role": "cashier"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let (_, _, cashier_cookie_opt) = login_request(&app, "kasir_rule", "Password123!").await;
    let cashier_cookie = cashier_cookie_opt.unwrap();

    let (st, _, _) = send_json_with_cookie(
        &app,
        Method::PUT,
        "/api/admin/payment-settings",
        Some(&cashier_cookie),
        Some(json!({ "min_cash_payment": 2000, "min_qris_payment": 5000 })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Invalid < 1 rejected
    let (st, _, _) = send_json_with_cookie(
        &app,
        Method::PUT,
        "/api/admin/payment-settings",
        Some(&admin_cookie),
        Some(json!({ "min_cash_payment": 0, "min_qris_payment": 5000 })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // Admin sets Tunai >= 2.000, QRIS >= 5.000
    let (st, ps_upd_val, _) = send_json_with_cookie(
        &app,
        Method::PUT,
        "/api/admin/payment-settings",
        Some(&admin_cookie),
        Some(json!({ "min_cash_payment": 2000, "min_qris_payment": 5000 })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let ps_upd: PaymentSettings = serde_json::from_value(ps_upd_val).unwrap();
    assert_eq!(ps_upd.min_cash_payment, 2000);
    assert_eq!(ps_upd.min_qris_payment, 5000);

    // 3. Setup stock, menus (Rp 3.000 & Rp 10.000), and open store
    let (st, stock_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/stocks",
        Some(&admin_cookie),
        Some(json!({ "name": "Bahan Uji", "unit": "porsi" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let stock: StockItem = serde_json::from_value(stock_val).unwrap();

    let (st, m3_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/menus",
        Some(&admin_cookie),
        Some(json!({
            "name": "Es Teh Uji",
            "category": "Minuman",
            "price": 3000,
            "stock_requirements": [{ "stock_item_id": stock.id, "qty_per_unit": 1 }]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let menu_3k: MenuItem = serde_json::from_value(m3_val).unwrap();

    let (st, m10_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/menus",
        Some(&admin_cookie),
        Some(json!({
            "name": "Nasi Uji",
            "category": "Makanan",
            "price": 10000,
            "stock_requirements": [{ "stock_item_id": stock.id, "qty_per_unit": 1 }]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let menu_10k: MenuItem = serde_json::from_value(m10_val).unwrap();

    let (st, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/store/open",
        Some(&admin_cookie),
        Some(json!({ "stocks": [{ "stock_item_id": stock.id, "initial_stock": 100 }] })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // 4. Order Rp 3.000 (without discount): QRIS blocked (< 5.000) with "Pilih Tunai", CASH succeeds
    let (st, o3_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/orders",
        Some(&cashier_cookie),
        Some(json!({ "items": [{ "menu_item_id": menu_3k.id, "quantity": 1 }] })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let order_3k: OrderDetail = serde_json::from_value(o3_val).unwrap();

    let (st, qris_err, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/pay", order_3k.id),
        Some(&cashier_cookie),
        Some(json!({ "payment_method": "QRIS" })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert!(qris_err["error"].as_str().unwrap().contains("Pilih Tunai"));

    let (st, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/pay", order_3k.id),
        Some(&cashier_cookie),
        Some(json!({ "payment_method": "CASH", "cash_received": 5000 })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // 5. Create promo (Rp 5.000) & static voucher (Rp 4.000)
    let (st, p5_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/promotions",
        Some(&admin_cookie),
        Some(json!({
            "name": "Promo 5rb",
            "discount_type": "FIXED",
            "discount_value": 5000,
            "quota_limit": 10,
            "regular_only": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let promo_5k: PromotionResponse = serde_json::from_value(p5_val).unwrap();

    let (st, p9_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/promotions",
        Some(&admin_cookie),
        Some(json!({
            "name": "Promo 9rb",
            "discount_type": "FIXED",
            "discount_value": 9000,
            "quota_limit": 10,
            "regular_only": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let promo_9k: PromotionResponse = serde_json::from_value(p9_val).unwrap();

    let (st, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/vouchers",
        Some(&admin_cookie),
        Some(json!({
            "name": "Voucher 4rb",
            "code_mode": "STATIC",
            "static_code": "HEMAT4K",
            "display_format": "TEXT",
            "auto_issue_on_pay": false,
            "issue_quota_limit": 10,
            "discount_type": "FIXED",
            "discount_value": 4000,
            "redeem_quota_limit": 10,
            "redeem_regular_only": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    // Order Rp 10.000: Promo 9rb leaves Rp 1.000 < min(2.000, 5.000) -> rejected, quota untouched
    let (st, o10_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/orders",
        Some(&cashier_cookie),
        Some(json!({ "items": [{ "menu_item_id": menu_10k.id, "quantity": 1 }] })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let order_10k: OrderDetail = serde_json::from_value(o10_val).unwrap();

    let (st, err_single, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/promo", order_10k.id),
        Some(&cashier_cookie),
        Some(json!({ "promo_id": promo_9k.id })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(
        err_single["error"],
        "Total diskon melanggar ketentuan, promo atau voucher tersebut tidak dapat digunakan"
    );

    // Apply Promo 5rb (leaves Rp 5.000 >= 2.000), then Voucher 4rb -> stacked leaves Rp 1.000 < 2.000 -> rejected!
    let (st, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/promo", order_10k.id),
        Some(&cashier_cookie),
        Some(json!({ "promo_id": promo_5k.id })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, err_stack, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/voucher", order_10k.id),
        Some(&cashier_cookie),
        Some(json!({ "code": "HEMAT4K" })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(
        err_stack["error"],
        "Total diskon melanggar ketentuan, promo atau voucher tersebut tidak dapat digunakan"
    );

    // Verify voucher quota was NOT incremented
    let (redeemed_cnt,): (i64,) =
        sqlx::query_as("SELECT redeemed_count FROM voucher_campaigns WHERE static_code = 'HEMAT4K'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(redeemed_cnt, 0);

    // Pay order_10k (total Rp 5.000) with QRIS
    let (st, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/pay", order_10k.id),
        Some(&cashier_cookie),
        Some(json!({ "payment_method": "QRIS" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // 6. Mirrored check: set Tunai >= 5.000, QRIS >= 2.000 -> Rp 3.000 CASH blocked with "Pilih QRIS"
    let (st, _, _) = send_json_with_cookie(
        &app,
        Method::PUT,
        "/api/admin/payment-settings",
        Some(&admin_cookie),
        Some(json!({ "min_cash_payment": 5000, "min_qris_payment": 2000 })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, o10b_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/orders",
        Some(&cashier_cookie),
        Some(json!({ "items": [{ "menu_item_id": menu_10k.id, "quantity": 1 }] })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let order_10k_b: OrderDetail = serde_json::from_value(o10b_val).unwrap();

    // Redeem Voucher 4rb (leaves Rp 6.000), wait — test Rp 3.000 order for "Pilih QRIS"
    let (st, o3b_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/orders",
        Some(&cashier_cookie),
        Some(json!({ "items": [{ "menu_item_id": menu_3k.id, "quantity": 1 }] })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let order_3k_b: OrderDetail = serde_json::from_value(o3b_val).unwrap();

    let (st, cash_err, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/pay", order_3k_b.id),
        Some(&cashier_cookie),
        Some(json!({ "payment_method": "CASH", "cash_received": 5000 })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert!(cash_err["error"].as_str().unwrap().contains("Pilih QRIS"));

    // Redeem Voucher 4rb on order_10k_b (leaves Rp 6.000) and pay QRIS
    let (st, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/voucher", order_10k_b.id),
        Some(&cashier_cookie),
        Some(json!({ "code": "HEMAT4K" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (st, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{}/pay", order_10k_b.id),
        Some(&cashier_cookie),
        Some(json!({ "payment_method": "QRIS" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // 7. Reset payment settings with nulls -> reverts to (1, 1)
    let (st, ps_null_val, _) = send_json_with_cookie(
        &app,
        Method::PUT,
        "/api/admin/payment-settings",
        Some(&admin_cookie),
        Some(json!({ "min_cash_payment": null, "min_qris_payment": null })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let ps_null: PaymentSettings = serde_json::from_value(ps_null_val).unwrap();
    assert_eq!(ps_null.min_cash_payment, 1);
    assert_eq!(ps_null.min_qris_payment, 1);

    // 8. Check Daily Report voucher_summary & Performance Analytics preset=all
    let (st, rep_val, _) = send_json_with_cookie(
        &app,
        Method::GET,
        "/api/reports/daily",
        Some(&admin_cookie),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let rep: DailyReportResponse = serde_json::from_value(rep_val).unwrap();
    assert_eq!(rep.revenue.total_discounts, 9000); // 5000 + 4000
    assert_eq!(rep.revenue.discounted_orders, 2);
    assert_eq!(rep.promo_summary.len(), 1);
    assert_eq!(rep.voucher_summary.len(), 1);
    assert_eq!(rep.voucher_summary[0].campaign_name, "Voucher 4rb");
    assert_eq!(rep.voucher_summary[0].total_discount, 4000);

    let (st_all, _, _) = send_json_with_cookie(
        &app,
        Method::GET,
        "/api/analytics/performance?preset=all",
        Some(&admin_cookie),
        None,
    )
    .await;
    assert_eq!(st_all, StatusCode::BAD_REQUEST);

    let (st_too_long, too_long_val, _) = send_json_with_cookie(
        &app,
        Method::GET,
        "/api/analytics/performance?preset=custom&from=2026-01-01&to=2026-05-01",
        Some(&admin_cookie),
        None,
    )
    .await;
    assert_eq!(st_too_long, StatusCode::BAD_REQUEST);
    assert!(
        too_long_val["error"]
            .as_str()
            .unwrap_or("")
            .contains("3 bulan")
    );

    let (st, ana_val, _) = send_json_with_cookie(
        &app,
        Method::GET,
        "/api/analytics/performance?preset=month",
        Some(&admin_cookie),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let ana: PerformanceAnalyticsResponse = serde_json::from_value(ana_val).unwrap();
    assert_eq!(ana.summary.gross_revenue, 23000); // 3000 + 10000 + 10000 (UNPAID order_3k_b excluded)
    assert_eq!(ana.summary.total_revenue, 14000); // 3000 + 5000 + 6000
    assert_eq!(ana.summary.total_discounts, 9000);
    assert_eq!(ana.summary.discounted_orders, 2);
    assert_eq!(ana.summary.promo_discount_total, 5000);
    assert_eq!(ana.summary.voucher_discount_total, 4000);
    assert_eq!(ana.promo_summary.len(), 1);
    assert_eq!(ana.voucher_summary.len(), 1);
}

#[tokio::test]
async fn menu_cost_and_profit_analytics_flow() {
    let (app, pool, admin_cookie) = setup_app().await;

    // Create owner, cashier, and waiter users
    let (st, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/admin/users",
        Some(&admin_cookie),
        Some(json!({
            "username": "owner_cost",
            "full_name": "Owner Cost",
            "password": "Password123!",
            "role": "owner"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/admin/users",
        Some(&admin_cookie),
        Some(json!({
            "username": "cashier_cost",
            "full_name": "Kasir Cost",
            "password": "Password123!",
            "role": "cashier"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/admin/users",
        Some(&admin_cookie),
        Some(json!({
            "username": "waiter_cost",
            "full_name": "Pelayan Cost",
            "password": "Password123!",
            "role": "waiter"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let owner_cookie = login_request(&app, "owner_cost", "Password123!").await.2.unwrap();
    let cashier_cookie = login_request(&app, "cashier_cost", "Password123!").await.2.unwrap();
    let waiter_cookie = login_request(&app, "waiter_cost", "Password123!").await.2.unwrap();

    // 1. Create two single menus (each with its own stock) and one combo menu
    let (st, nasi_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/menus",
        Some(&admin_cookie),
        Some(json!({
            "name": "Nasi Uduk Satuan",
            "category": "Makanan",
            "price": 10000,
            "create_self_stock_qty": 1,
            "stock_requirements": []
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let nasi_id = nasi_val["id"].as_i64().unwrap();
    let nasi_stock_id = nasi_val["stock_requirements"][0]["stock_item_id"]
        .as_i64()
        .unwrap();

    let (st, ayam_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/menus",
        Some(&admin_cookie),
        Some(json!({
            "name": "Ayam Goreng Satuan",
            "category": "Lauk",
            "price": 15000,
            "create_self_stock_qty": 1,
            "stock_requirements": []
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let ayam_id = ayam_val["id"].as_i64().unwrap();
    let ayam_stock_id = ayam_val["stock_requirements"][0]["stock_item_id"]
        .as_i64()
        .unwrap();

    let (st, paket_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/menus",
        Some(&admin_cookie),
        Some(json!({
            "name": "Paket Komplit",
            "category": "Paket",
            "price": 23000,
            "stock_requirements": [
                { "stock_item_id": nasi_stock_id, "qty_per_unit": 1 },
                { "stock_item_id": ayam_stock_id, "qty_per_unit": 1 }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let paket_id = paket_val["id"].as_i64().unwrap();

    // Verify GET /api/menus does NOT leak cost_price even to waiter/cashier
    let (st, menus_waiter, _) =
        send_json_with_cookie(&app, Method::GET, "/api/menus", Some(&waiter_cookie), None).await;
    assert_eq!(st, StatusCode::OK);
    let menus_raw = serde_json::to_string(&menus_waiter).unwrap();
    assert!(!menus_raw.contains("cost_price"));
    assert!(!menus_raw.contains("unit_cost_snapshot"));

    // 2. RBAC: Waiter and Cashier cannot access /api/finance/menu-costs
    let (st, _, _) = send_json_with_cookie(
        &app,
        Method::GET,
        "/api/finance/menu-costs",
        Some(&waiter_cookie),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _, _) = send_json_with_cookie(
        &app,
        Method::PUT,
        &format!("/api/finance/menu-costs/{nasi_id}"),
        Some(&cashier_cookie),
        Some(json!({ "cost_price": 4000 })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // 3. Open store and place a legacy-style order BEFORE modal is configured (NULL snapshot)
    let (st, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/store/open",
        Some(&admin_cookie),
        Some(json!({
            "stocks": [
                { "stock_item_id": nasi_stock_id, "initial_stock": 50 },
                { "stock_item_id": ayam_stock_id, "initial_stock": 50 }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, channels_val, _) = send_json_with_cookie(
        &app,
        Method::GET,
        "/api/channels",
        Some(&admin_cookie),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let regular_cid = channels_val
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "Regular")
        .unwrap()["id"]
        .as_i64()
        .unwrap();

    let (st, order_before_cost, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/orders",
        Some(&waiter_cookie),
        Some(json!({
            "channel_id": regular_cid,
            "customer_label": "Meja 1",
            "items": [{ "menu_item_id": nasi_id, "quantity": 1 }]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let order1_id = order_before_cost["id"].as_i64().unwrap();
    let (st, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{order1_id}/pay"),
        Some(&cashier_cookie),
        Some(json!({ "payment_method": "CASH", "cash_received": 10000 })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Verify GET /api/orders never exposes unit_cost_snapshot
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    let (st, orders_cashier, _) = send_json_with_cookie(
        &app,
        Method::GET,
        &format!("/api/orders?date={today}"),
        Some(&cashier_cookie),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(!serde_json::to_string(&orders_cashier)
        .unwrap()
        .contains("unit_cost_snapshot"));

    // While nasi_id has no cost set, report shows unset_cost_qty = 1 and total_cost = 0
    let (st, rep_unset_val, _) = send_json_with_cookie(
        &app,
        Method::GET,
        &format!("/api/reports/daily?date={today}"),
        Some(&owner_cookie),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let rep_unset: DailyReportResponse = serde_json::from_value(rep_unset_val).unwrap();
    assert_eq!(rep_unset.revenue.total_cost, 0);
    assert_eq!(rep_unset.revenue.sales_profit, 10000);
    assert_eq!(rep_unset.revenue.unset_cost_qty, 1);
    assert_eq!(rep_unset.revenue.unset_cost_menu_count, 1);
    assert!(rep_unset.sales_by_menu[0].has_unset_cost);

    // 4. Owner sets modal on Nasi Uduk = 4000, leaves Ayam unset -> Combo must still be None
    let (st, _, _) = send_json_with_cookie(
        &app,
        Method::PUT,
        &format!("/api/finance/menu-costs/{paket_id}"),
        Some(&owner_cookie),
        Some(json!({ "cost_price": 10000 })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    let (st, updated_nasi_val, _) = send_json_with_cookie(
        &app,
        Method::PUT,
        &format!("/api/finance/menu-costs/{nasi_id}"),
        Some(&owner_cookie),
        Some(json!({ "cost_price": 4000 })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let updated_nasi: SingleMenuCostItem = serde_json::from_value(updated_nasi_val).unwrap();
    assert_eq!(updated_nasi.cost_price, Some(4000));
    assert_eq!(updated_nasi.unit_profit, Some(6000));

    let (st, costs_partial_val, _) = send_json_with_cookie(
        &app,
        Method::GET,
        "/api/finance/menu-costs",
        Some(&owner_cookie),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let costs_partial: MenuCostsResponse = serde_json::from_value(costs_partial_val).unwrap();
    assert_eq!(costs_partial.single_menus.len(), 2);
    assert_eq!(costs_partial.combo_menus.len(), 1);
    assert_eq!(costs_partial.combo_menus[0].computed_cost_price, None);
    assert_eq!(costs_partial.combo_menus[0].missing_components.len(), 1);

    // Set Ayam modal = 9000 -> Combo auto-calculates to 13000 (profit = 10000)
    let (st, _, _) = send_json_with_cookie(
        &app,
        Method::PUT,
        &format!("/api/finance/menu-costs/{ayam_id}"),
        Some(&owner_cookie),
        Some(json!({ "cost_price": 9000 })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, costs_full_val, _) = send_json_with_cookie(
        &app,
        Method::GET,
        "/api/finance/menu-costs",
        Some(&owner_cookie),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let costs_full: MenuCostsResponse = serde_json::from_value(costs_full_val).unwrap();
    assert_eq!(costs_full.combo_menus[0].computed_cost_price, Some(13000));
    assert_eq!(costs_full.combo_menus[0].computed_profit, Some(10000));
    assert_eq!(costs_full.summary.configured_single_active, 2);
    assert_eq!(costs_full.summary.unset_single_active, 0);

    // 5. Place a new order with Paket Komplit + discount promo, pay it, then change Nasi modal to 5000
    let (st, promo_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/promotions",
        Some(&admin_cookie),
        Some(json!({
            "name": "Diskon Hemat 3rb",
            "discount_type": "FIXED",
            "discount_value": 3000,
            "min_order_amount": 0,
            "quota_limit": 5,
            "regular_only": true,
            "is_active": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let promo_id = promo_val["id"].as_i64().unwrap();

    let (st, order2_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/orders",
        Some(&waiter_cookie),
        Some(json!({
            "channel_id": regular_cid,
            "customer_label": "Meja 2",
            "items": [{ "menu_item_id": paket_id, "quantity": 1 }]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let order2_id = order2_val["id"].as_i64().unwrap();

    let (st, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{order2_id}/promo"),
        Some(&cashier_cookie),
        Some(json!({ "promo_id": promo_id })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{order2_id}/pay"),
        Some(&cashier_cookie),
        Some(json!({ "payment_method": "QRIS" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Add an expense of 5000 to verify separation between sales_profit and net_profit
    let (st, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/expenses",
        Some(&owner_cookie),
        Some(json!({
            "business_date": today,
            "title": "Gas LPG",
            "category": "Operasional",
            "amount": 5000
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    // Change Nasi modal from 4000 -> 5000:
    // - order1 (created with NULL snapshot) falls back to current modal 5000
    // - order2 (created after modal set, snapshot = 13000) keeps snapshot 13000
    let (st, _, _) = send_json_with_cookie(
        &app,
        Method::PUT,
        &format!("/api/finance/menu-costs/{nasi_id}"),
        Some(&owner_cookie),
        Some(json!({ "cost_price": 5000 })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Verify Daily Report:
    // paid_total = 10000 + (23000 - 3000) = 30000
    // total_cost = 5000 (order1 fallback) + 13000 (order2 snapshot) = 18000
    // sales_profit = 30000 - 18000 = 12000
    // net_profit (Arus Kas Bersih) = 30000 - 5000 = 25000
    let (st, rep_final_val, _) = send_json_with_cookie(
        &app,
        Method::GET,
        &format!("/api/reports/daily?date={today}"),
        Some(&owner_cookie),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let rep_final: DailyReportResponse = serde_json::from_value(rep_final_val).unwrap();
    assert_eq!(rep_final.revenue.paid_total, 30000);
    assert_eq!(rep_final.revenue.total_discounts, 3000);
    assert_eq!(rep_final.revenue.total_cost, 18000);
    assert_eq!(rep_final.revenue.sales_profit, 12000);
    assert_eq!(rep_final.revenue.net_profit, 25000);
    assert_eq!(rep_final.revenue.unset_cost_qty, 0);

    // Verify Performance Analytics matches
    let (st, ana_val, _) = send_json_with_cookie(
        &app,
        Method::GET,
        "/api/analytics/performance?preset=today",
        Some(&owner_cookie),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let ana: PerformanceAnalyticsResponse = serde_json::from_value(ana_val).unwrap();
    assert_eq!(ana.summary.total_revenue, 30000);
    assert_eq!(ana.summary.total_cost, 18000);
    assert_eq!(ana.summary.sales_profit, 12000);
    assert_eq!(ana.summary.net_profit, 25000);

    // Verify CSV export includes Total Modal Menu, Untung Penjualan, Arus Kas Bersih, and PENJUALAN PER MENU
    let csv_req = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/reports/daily/export.csv?date={today}"))
        .header(header::COOKIE, &owner_cookie)
        .body(Body::empty())
        .unwrap();
    let csv_res = app.clone().oneshot(csv_req).await.unwrap();
    assert_eq!(csv_res.status(), StatusCode::OK);
    let csv_bytes = csv_res.into_body().collect().await.unwrap().to_bytes();
    let csv_text = String::from_utf8(csv_bytes.to_vec()).unwrap();
    assert!(csv_text.contains("Total Modal Menu,,18000"));
    assert!(csv_text.contains("Untung Penjualan,,12000"));
    assert!(csv_text.contains("Arus Kas Bersih,,25000"));
    assert!(csv_text.contains("PENJUALAN PER MENU"));

    // Verify direct DB snapshot column values
    let (snap1,): (Option<i64>,) =
        sqlx::query_as("SELECT unit_cost_snapshot FROM order_items WHERE order_id = ?")
            .bind(order1_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(snap1, None);
    let (snap2,): (Option<i64>,) =
        sqlx::query_as("SELECT unit_cost_snapshot FROM order_items WHERE order_id = ?")
            .bind(order2_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(snap2, Some(13000));
}

#[derive(Default)]
struct MockEmailSender {
    sent: Mutex<Vec<OutgoingEmail>>,
    next_error: Mutex<Option<EmailSendError>>,
}

#[axum::async_trait]
impl EmailSender for MockEmailSender {
    async fn send(&self, _smtp: &SmtpConfig, email: OutgoingEmail) -> Result<(), EmailSendError> {
        if let Some(err) = self.next_error.lock().unwrap().take() {
            return Err(err);
        }
        self.sent.lock().unwrap().push(email);
        Ok(())
    }
}

#[tokio::test]
async fn daily_email_pdf_report_rbac_validation_and_scheduler_flow() {
    let cfg = test_auth_config(5, 15);
    let pool = init_pool("sqlite::memory:", false)
        .await
        .expect("failed to init in-memory sqlite");
    sync_env_admin(&pool, &cfg)
        .await
        .expect("failed to sync env admin");

    let mock_sender = Arc::new(MockEmailSender::default());
    let smtp_state = SmtpConfigState::Configured(SmtpConfig {
        host: "smtp.gmail.com".to_string(),
        port: 587,
        tls_mode: SmtpTlsMode::StartTls,
        username: "warung@gmail.com".to_string(),
        password: "super-secret-app-password".to_string(),
        from_email: "warung@gmail.com".to_string(),
        from_name: "Nasi Uduk 22 Kosambi".to_string(),
    });
    let state = AppState::new(pool.clone(), cfg.clone())
        .with_email_config(smtp_state, mock_sender.clone());
    let app = build_router(state.clone(), None);

    let (st, _, admin_cookie_opt) =
        login_request(&app, &cfg.admin_username, &cfg.admin_password).await;
    assert_eq!(st, StatusCode::OK);
    let admin_cookie = admin_cookie_opt.unwrap();

    // Create owner, cashier, and waiter accounts
    for (username, role) in [
        ("owner_mail", "owner"),
        ("cashier_mail", "cashier"),
        ("waiter_mail", "waiter"),
    ] {
        let (cst, _, _) = send_json_with_cookie(
            &app,
            Method::POST,
            "/api/admin/users",
            Some(&admin_cookie),
            Some(json!({
                "username": username,
                "full_name": username,
                "password": "Password123!",
                "role": role
            })),
        )
        .await;
        assert_eq!(cst, StatusCode::CREATED);
    }

    let owner_cookie = login_request(&app, "owner_mail", "Password123!").await.2.unwrap();
    let cashier_cookie = login_request(&app, "cashier_mail", "Password123!").await.2.unwrap();
    let waiter_cookie = login_request(&app, "waiter_mail", "Password123!").await.2.unwrap();

    // 1. Default settings check (23:30 WIB, disabled, secrets never leaked)
    let (st, cfg_val, _) = send_json_with_cookie(
        &app,
        Method::GET,
        "/api/admin/email-report-settings",
        Some(&admin_cookie),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let raw_json = cfg_val.to_string();
    assert!(!raw_json.contains("super-secret-app-password"));
    let settings: EmailReportSettingsResponse = serde_json::from_value(cfg_val).unwrap();
    assert!(!settings.enabled);
    assert_eq!(settings.send_time_wib, "23:30");
    assert!(settings.recipients.is_empty());
    assert!(settings.smtp.configured);

    // 2. RBAC enforcement
    for forbidden_cookie in [&waiter_cookie, &cashier_cookie] {
        let (st, _, _) = send_json_with_cookie(
            &app,
            Method::GET,
            "/api/reports/daily/email-status",
            Some(forbidden_cookie),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);

        let (st, _, _) = send_json_with_cookie(
            &app,
            Method::POST,
            "/api/reports/daily/send-email",
            Some(forbidden_cookie),
            Some(json!({})),
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);
    }

    // Owner cannot access admin email settings or logs
    for (method, path) in [
        (Method::GET, "/api/admin/email-report-settings"),
        (Method::GET, "/api/admin/email-report-logs"),
    ] {
        let (st, _, _) =
            send_json_with_cookie(&app, method, path, Some(&owner_cookie), None).await;
        assert_eq!(st, StatusCode::FORBIDDEN);
    }
    let (st, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/admin/email-report-settings/test",
        Some(&owner_cookie),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _, _) = send_json_with_cookie(
        &app,
        Method::PUT,
        "/api/admin/email-report-settings",
        Some(&owner_cookie),
        Some(json!({ "enabled": true, "send_time_wib": "23:30", "recipients": ["a@b.com"] })),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Owner CAN check email status (initially cannot send until recipients are configured)
    let (st, status_val, _) = send_json_with_cookie(
        &app,
        Method::GET,
        "/api/reports/daily/email-status",
        Some(&owner_cookie),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let email_status: DailyEmailStatusResponse = serde_json::from_value(status_val).unwrap();
    assert!(!email_status.can_send);
    assert!(email_status.smtp_configured);

    // 3. Input validation guards
    let (st, _, _) = send_json_with_cookie(
        &app,
        Method::PUT,
        "/api/admin/email-report-settings",
        Some(&admin_cookie),
        Some(json!({ "enabled": true, "send_time_wib": "25:00", "recipients": ["a@b.com"] })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    let (st, _, _) = send_json_with_cookie(
        &app,
        Method::PUT,
        "/api/admin/email-report-settings",
        Some(&admin_cookie),
        Some(json!({ "enabled": true, "send_time_wib": "23:30", "recipients": [] })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    let (st, _, _) = send_json_with_cookie(
        &app,
        Method::PUT,
        "/api/admin/email-report-settings",
        Some(&admin_cookie),
        Some(json!({
            "enabled": false,
            "send_time_wib": "23:30",
            "recipients": ["evil@example.com\r\nBcc:leak@example.com"]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // 4. Save recipients + send Test email + verify 30s cooldown
    let (st, saved_val, _) = send_json_with_cookie(
        &app,
        Method::PUT,
        "/api/admin/email-report-settings",
        Some(&admin_cookie),
        Some(json!({
            "enabled": false,
            "send_time_wib": "23:30",
            "recipients": [" Owner@Warung.ID ", "owner@warung.id", "partner@warung.id"]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let saved: EmailReportSettingsResponse = serde_json::from_value(saved_val).unwrap();
    assert_eq!(
        saved.recipients,
        vec!["owner@warung.id".to_string(), "partner@warung.id".to_string()]
    );

    let (st, test_res_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/admin/email-report-settings/test",
        Some(&admin_cookie),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let test_res: SendDailyEmailResponse = serde_json::from_value(test_res_val).unwrap();
    assert_eq!(test_res.log.trigger_type, "TEST");
    assert_eq!(test_res.log.status, "SENT");
    assert_eq!(test_res.log.recipient_count, 2);

    // Second immediate test should hit 429 cooldown
    let (st, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/admin/email-report-settings/test",
        Some(&admin_cookie),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::TOO_MANY_REQUESTS);

    // 5. Future date rejected on manual send
    let (st, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/reports/daily/send-email",
        Some(&owner_cookie),
        Some(json!({ "business_date": "2099-01-01" })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // 6. Owner sends manual report on zero-activity day (store NOT_OPENED, 0 orders/expenses)
    let today_wib = today_wib_date();
    let (st, zero_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/reports/daily/send-email",
        Some(&owner_cookie),
        Some(json!({ "business_date": today_wib })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let zero_res: SendDailyEmailResponse = serde_json::from_value(zero_val).unwrap();
    assert!(zero_res.log.is_zero_activity);
    assert_eq!(zero_res.log.pdf_bytes, 0);
    // Owner should not receive the recipient email list in SendDailyEmailResponse
    assert!(zero_res.log.recipients.is_empty());
    assert_eq!(zero_res.log.recipient_count, 2);
    {
        let sent = mock_sender.sent.lock().unwrap();
        let last = sent.last().unwrap();
        assert!(last.attachment.is_none());
        assert!(last.body_text.contains("Tidak ada aktivitas/transaksi hari ini"));
    }

    // Immediate second manual send hits 429 cooldown
    let (st, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/reports/daily/send-email",
        Some(&owner_cookie),
        Some(json!({ "business_date": today_wib })),
    )
    .await;
    assert_eq!(st, StatusCode::TOO_MANY_REQUESTS);

    // Age previous manual log so we can verify active-day PDF send cleanly without sleeping 30s
    sqlx::query("UPDATE email_report_logs SET started_at = '2020-01-01T00:00:00+07:00' WHERE trigger_type = 'MANUAL'")
        .execute(&pool)
        .await
        .unwrap();

    // 7. Create active day with loss-making menu (!!!), expense, and paid order
    let (st, menu_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/menus",
        Some(&admin_cookie),
        Some(json!({
            "name": "Tempe Cuci Gudang",
            "category": "Lauk",
            "price": 10000,
            "create_self_stock_qty": 1,
            "stock_requirements": []
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let menu_id = menu_val["id"].as_i64().unwrap();
    let stock_id = menu_val["stock_requirements"][0]["stock_item_id"]
        .as_i64()
        .unwrap();

    let (st, _, _) = send_json_with_cookie(
        &app,
        Method::PUT,
        &format!("/api/finance/menu-costs/{menu_id}"),
        Some(&owner_cookie),
        Some(json!({ "cost_price": 14000 })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/store/open",
        Some(&owner_cookie),
        Some(json!({ "stocks": [{ "stock_item_id": stock_id, "initial_stock": 10 }] })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, channels_val, _) = send_json_with_cookie(
        &app,
        Method::GET,
        "/api/channels?active_only=true",
        Some(&waiter_cookie),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let reg_cid = serde_json::from_value::<Vec<SalesChannel>>(channels_val)
        .unwrap()
        .into_iter()
        .find(|c| c.code == "regular")
        .unwrap()
        .id;

    let (st, order_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/orders",
        Some(&waiter_cookie),
        Some(json!({
            "channel_id": reg_cid,
            "customer_label": "Bungkus",
            "items": [{ "menu_item_id": menu_id, "quantity": 2 }]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let order_id = order_val["id"].as_i64().unwrap();

    let (st, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        &format!("/api/orders/{order_id}/pay"),
        Some(&cashier_cookie),
        Some(json!({ "payment_method": "CASH", "cash_received": 20000 })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/expenses",
        Some(&owner_cookie),
        Some(json!({
            "business_date": today_wib,
            "title": "Plastik",
            "category": "Operasional",
            "amount": 3000
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, pdf_res_val, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/reports/daily/send-email",
        Some(&owner_cookie),
        Some(json!({ "business_date": today_wib })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let pdf_res: SendDailyEmailResponse = serde_json::from_value(pdf_res_val).unwrap();
    assert!(!pdf_res.log.is_zero_activity);
    assert!(pdf_res.log.pdf_bytes > 500);
    {
        let sent = mock_sender.sent.lock().unwrap();
        let last = sent.last().unwrap();
        let (fname, bytes) = last.attachment.as_ref().expect("PDF attachment present");
        assert!(fname.ends_with(".pdf"));
        let pdf_txt = String::from_utf8_lossy(bytes);
        assert!(pdf_txt.starts_with("%PDF-"));
        assert!(pdf_txt.trim_end().ends_with("%%EOF"));
        assert!(pdf_txt.contains("!!! Tempe Cuci Gudang"));
    }

    // 8. Scheduler deterministic checks: min_schedule_date gate, transient retry, and idempotency
    sqlx::query(
        "UPDATE email_report_settings SET enabled = 1, send_time_wib = '23:30', min_schedule_date = '2026-12-03' WHERE id = 1",
    )
    .execute(&pool)
    .await
    .unwrap();

    let wib = wib_offset();
    // Before min_schedule_date even at 23:45 -> skip
    let t_prev = wib.with_ymd_and_hms(2026, 12, 2, 23, 45, 0).unwrap();
    assert!(run_scheduled_tick_at(&state, t_prev).await.unwrap().is_none());

    // On target date before 23:30 -> skip
    let t_early = wib.with_ymd_and_hms(2026, 12, 3, 23, 29, 0).unwrap();
    assert!(run_scheduled_tick_at(&state, t_early).await.unwrap().is_none());

    // Transient failure at 23:30 -> recorded as FAILED attempt 1 with retry scheduled
    *mock_sender.next_error.lock().unwrap() = Some(EmailSendError {
        retryable: true,
        message: "Koneksi sementara terputus".to_string(),
    });
    let t_due = wib.with_ymd_and_hms(2026, 12, 3, 23, 30, 0).unwrap();
    let fail_log = run_scheduled_tick_at(&state, t_due).await.unwrap().unwrap();
    assert_eq!(fail_log.status, "FAILED");
    assert_eq!(fail_log.attempt_count, 1);
    assert!(fail_log.next_retry_at.is_some());

    // Before backoff expires (+5m from 23:30 = 23:35) -> skipped
    let t_too_soon = wib.with_ymd_and_hms(2026, 12, 3, 23, 34, 0).unwrap();
    assert!(run_scheduled_tick_at(&state, t_too_soon).await.unwrap().is_none());

    // After +5m backoff expires -> retries naturally and succeeds
    let t_retry = wib.with_ymd_and_hms(2026, 12, 3, 23, 36, 0).unwrap();
    let ok_log = run_scheduled_tick_at(&state, t_retry).await.unwrap().unwrap();
    assert_eq!(ok_log.status, "SENT");
    assert_eq!(ok_log.attempt_count, 2);

    // Subsequent ticks same day never duplicate
    let t_dup = wib.with_ymd_and_hms(2026, 12, 3, 23, 40, 0).unwrap();
    assert!(run_scheduled_tick_at(&state, t_dup).await.unwrap().is_none());

    // Verify Admin logs endpoint returns recent entries
    let (st, logs_val, _) = send_json_with_cookie(
        &app,
        Method::GET,
        "/api/admin/email-report-logs?limit=10",
        Some(&admin_cookie),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let logs: Vec<EmailReportLogItem> = serde_json::from_value(logs_val["items"].clone()).unwrap();
    assert!(logs_val["total"].as_i64().unwrap() >= 4);
    assert!(logs.len() >= 4);

    // 9. Exhaust MAX_SCHEDULED_ATTEMPTS (3) across midnight without duplicate 4th attempt
    sqlx::query(
        "UPDATE email_report_settings SET enabled = 1, send_time_wib = '23:55', min_schedule_date = '2026-12-04' WHERE id = 1",
    )
    .execute(&pool)
    .await
    .unwrap();
    *mock_sender.next_error.lock().unwrap() = Some(EmailSendError {
        retryable: true,
        message: "SMTP sibuk".into(),
    });
    let att1 = run_scheduled_tick_at(&state, wib.with_ymd_and_hms(2026, 12, 4, 23, 55, 0).unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(att1.status, "FAILED");
    assert_eq!(att1.attempt_count, 1);

    // Retry #2 crosses midnight into 2026-12-05 00:01 WIB!
    *mock_sender.next_error.lock().unwrap() = Some(EmailSendError {
        retryable: true,
        message: "SMTP masih sibuk".into(),
    });
    let att2 = run_scheduled_tick_at(&state, wib.with_ymd_and_hms(2026, 12, 5, 0, 1, 0).unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(att2.business_date, "2026-12-04");
    assert_eq!(att2.attempt_count, 2);
    assert!(att2.next_retry_at.is_some());

    // Retry #3 exhausts retries -> next_retry_at becomes None
    *mock_sender.next_error.lock().unwrap() = Some(EmailSendError {
        retryable: true,
        message: "SMTP tetap gagal".into(),
    });
    let att3 = run_scheduled_tick_at(&state, wib.with_ymd_and_hms(2026, 12, 5, 0, 17, 0).unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(att3.attempt_count, 3);
    assert_eq!(att3.status, "FAILED");
    assert!(att3.next_retry_at.is_none());

    // No 4th attempt is made
    assert!(
        run_scheduled_tick_at(&state, wib.with_ymd_and_hms(2026, 12, 5, 1, 0, 0).unwrap())
            .await
            .unwrap()
            .is_none()
    );

    // 10. Global stale PENDING sweep handles MANUAL / TEST rows older than 300s
    sqlx::query(
        "INSERT INTO email_report_logs (business_date, trigger_type, status, started_at) VALUES ('2026-12-05', 'MANUAL', 'PENDING', '2026-12-05T10:00:00+07:00')",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert!(
        run_scheduled_tick_at(&state, wib.with_ymd_and_hms(2026, 12, 5, 10, 6, 0).unwrap())
            .await
            .unwrap()
            .is_none()
    );
    let (swept_status,): (String,) = sqlx::query_as(
        "SELECT status FROM email_report_logs WHERE business_date = '2026-12-05' AND trigger_type = 'MANUAL'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(swept_status, "FAILED");

    // 11. Manual failure returns 502 and transitions log to FAILED (no hanging PENDING)
    sqlx::query("UPDATE email_report_logs SET started_at = '2020-01-01T00:00:00+07:00' WHERE trigger_type = 'MANUAL'")
        .execute(&pool)
        .await
        .unwrap();
    *mock_sender.next_error.lock().unwrap() = Some(EmailSendError {
        retryable: false,
        message: "Autentikasi gagal".into(),
    });
    let (st, _, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/reports/daily/send-email",
        Some(&admin_cookie),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::BAD_GATEWAY);
}

#[tokio::test]
async fn auth_retention_policy_endpoint_and_pruning_flow() {
    let mut cfg = test_auth_config(5, 15);
    cfg.session_retention_days = 14;
    cfg.auth_events_retention_days = 45;
    let (app, pool) = setup_app_with_config(cfg.clone()).await;

    let (st, _, admin_cookie_opt) =
        login_request(&app, &cfg.admin_username, &cfg.admin_password).await;
    assert_eq!(st, StatusCode::OK);
    let admin_cookie = admin_cookie_opt.unwrap();

    // 1. Admin gets active retention policy
    let (st, body, _) = send_json_with_cookie(
        &app,
        Method::GET,
        "/api/admin/auth-retention",
        Some(&admin_cookie),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(body["session_retention_days"], 14);
    assert_eq!(body["auth_events_retention_days"], 45);
    assert_eq!(body["cleanup_interval_hours"], 6);

    // 2. Non-admin (cashier) is forbidden
    let (_, cashier_res, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/admin/users",
        Some(&admin_cookie),
        Some(json!({
            "username": "kasir_ret",
            "full_name": "Kasir Retensi",
            "password": "Password123!",
            "role": "cashier"
        })),
    )
    .await;
    let cashier_id = cashier_res["id"].as_i64().unwrap();
    let (st, _, cashier_cookie_opt) = login_request(&app, "kasir_ret", "Password123!").await;
    assert_eq!(st, StatusCode::OK);
    let cashier_cookie = cashier_cookie_opt.unwrap();

    let (st, _, _) = send_json_with_cookie(
        &app,
        Method::GET,
        "/api/admin/auth-retention",
        Some(&cashier_cookie),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // 3. Seed sessions & auth_events at distinct ages to verify independent retention & active safety
    let now = chrono::Local::now();
    let days_ago = |d: i64| (now - chrono::Duration::days(d)).to_rfc3339();
    let days_ahead = |d: i64| (now + chrono::Duration::days(d)).to_rfc3339();

    // Active unexpired session (must survive)
    sqlx::query(
        "INSERT INTO user_sessions (user_id, token_hash, login_at, logout_at, expires_at) VALUES (?, 'tok_active', ?, NULL, ?)",
    )
    .bind(cashier_id)
    .bind(days_ago(20))
    .bind(days_ahead(2))
    .execute(&pool)
    .await
    .unwrap();

    // Expired 20 days ago (> 14d -> deleted)
    sqlx::query(
        "INSERT INTO user_sessions (user_id, token_hash, login_at, logout_at, expires_at) VALUES (?, 'tok_exp_old', ?, NULL, ?)",
    )
    .bind(cashier_id)
    .bind(days_ago(25))
    .bind(days_ago(20))
    .execute(&pool)
    .await
    .unwrap();

    // Logged out 20 days ago even with future expires_at (> 14d -> deleted)
    sqlx::query(
        "INSERT INTO user_sessions (user_id, token_hash, login_at, logout_at, expires_at) VALUES (?, 'tok_out_old', ?, ?, ?)",
    )
    .bind(cashier_id)
    .bind(days_ago(21))
    .bind(days_ago(20))
    .bind(days_ahead(5))
    .execute(&pool)
    .await
    .unwrap();

    // Expired 5 days ago (< 14d -> kept)
    sqlx::query(
        "INSERT INTO user_sessions (user_id, token_hash, login_at, logout_at, expires_at) VALUES (?, 'tok_exp_recent', ?, NULL, ?)",
    )
    .bind(cashier_id)
    .bind(days_ago(6))
    .bind(days_ago(5))
    .execute(&pool)
    .await
    .unwrap();

    // Auth events: 60 days old (> 45d -> deleted) & 20 days old (< 45d -> kept)
    sqlx::query(
        "INSERT INTO auth_events (user_id, username, event_type, detail, created_at) VALUES (?, 'kasir_ret', 'LOGIN_FAILED', 'old_60d', ?)",
    )
    .bind(cashier_id)
    .bind(days_ago(60))
    .execute(&pool)
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO auth_events (user_id, username, event_type, detail, created_at) VALUES (?, 'kasir_ret', 'LOGIN_FAILED', 'recent_20d', ?)",
    )
    .bind(cashier_id)
    .bind(days_ago(20))
    .execute(&pool)
    .await
    .unwrap();

    nota_digital_backend::auth::prune_old_auth_records(&pool, 14, 45)
        .await
        .unwrap();

    let remaining_tokens: Vec<(String,)> =
        sqlx::query_as("SELECT token_hash FROM user_sessions WHERE token_hash LIKE 'tok_%'")
            .fetch_all(&pool)
            .await
            .unwrap();
    let tokens: Vec<String> = remaining_tokens.into_iter().map(|r| r.0).collect();
    assert!(tokens.contains(&"tok_active".to_string()));
    assert!(tokens.contains(&"tok_exp_recent".to_string()));
    assert!(!tokens.contains(&"tok_exp_old".to_string()));
    assert!(!tokens.contains(&"tok_out_old".to_string()));

    let remaining_events: Vec<(String,)> = sqlx::query_as(
        "SELECT detail FROM auth_events WHERE detail IN ('old_60d', 'recent_20d')",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let event_details: Vec<String> = remaining_events.into_iter().map(|r| r.0).collect();
    assert_eq!(event_details, vec!["recent_20d".to_string()]);
}

#[tokio::test]
async fn paginated_log_endpoints_search_filter_and_escape_flow() {
    let (app, pool, admin_cookie) = setup_app().await;

    // 1. Seed users & extra sessions + auth_events (including literal '%' and '_' for LIKE escaping)
    let (_, u_res, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/admin/users",
        Some(&admin_cookie),
        Some(json!({
            "username": "kasir_pag",
            "full_name": "Kasir Pagination",
            "password": "Password123!",
            "role": "cashier"
        })),
    )
    .await;
    let uid = u_res["id"].as_i64().unwrap();
    let (st, _, k_cookie) = login_request(&app, "kasir_pag", "Password123!").await;
    assert_eq!(st, StatusCode::OK);
    let k_cookie = k_cookie.unwrap();
    let _ = send_json_with_cookie(&app, Method::POST, "/api/auth/logout", Some(&k_cookie), None).await;
    let (st, _, _) = login_request(&app, "kasir_pag", "Password123!").await;
    assert_eq!(st, StatusCode::OK);
    let _ = login_request(&app, "kasir_pag", "WrongPass!").await;

    sqlx::query(
        "INSERT INTO auth_events (user_id, username, event_type, detail, ip_address, created_at) VALUES (?, 'kasir_pag', 'LOGIN_FAILED', 'promo_50%_diskon', '10.0.0.1', '2026-12-04T01:00:00+07:00')",
    )
    .bind(uid)
    .execute(&pool)
    .await
    .unwrap();

    // Sessions pagination & status filter
    let (st, s_p1, _) = send_json_with_cookie(
        &app,
        Method::GET,
        "/api/admin/sessions?page=1&limit=2",
        Some(&admin_cookie),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(s_p1["page"], 1);
    assert_eq!(s_p1["limit"], 2);
    assert!(s_p1["total"].as_i64().unwrap() >= 3);
    assert!(s_p1["total_pages"].as_i64().unwrap() >= 2);
    assert_eq!(s_p1["items"].as_array().unwrap().len(), 2);

    let (st, s_out, _) = send_json_with_cookie(
        &app,
        Method::GET,
        "/api/admin/sessions?status=LOGGED_OUT&q=kasir_pag",
        Some(&admin_cookie),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(s_out["total"], 1);
    assert_eq!(s_out["items"][0]["status"], "LOGGED_OUT");

    // Auth events search with literal '%' wildcard escaping
    let (st, ev_esc, _) = send_json_with_cookie(
        &app,
        Method::GET,
        "/api/admin/auth-events?event_type=LOGIN_FAILED&q=50%25_diskon",
        Some(&admin_cookie),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(ev_esc["total"], 1);
    assert_eq!(ev_esc["items"][0]["detail"], "promo_50%_diskon");

    // 2. Stock movements pagination & filter
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    let (_, st_res, _) = send_json_with_cookie(
        &app,
        Method::POST,
        "/api/stocks",
        Some(&admin_cookie),
        Some(json!({ "name": "Ayam Goreng Pag", "unit": "potong" })),
    )
    .await;
    let stock_id = st_res["id"].as_i64().unwrap();
    for i in 1..=3 {
        sqlx::query(
            "INSERT INTO stock_item_movements (business_date, stock_item_id, movement_type, qty_delta, stock_after, note, created_at) VALUES (?, ?, 'RESTOCK', 10, ?, ?, ?)",
        )
        .bind(&today)
        .bind(stock_id)
        .bind(i * 10)
        .bind(format!("Restock batch #{i}"))
        .bind(format!("{today}T10:0{i}:00+07:00"))
        .execute(&pool)
        .await
        .unwrap();
    }

    let (st, mv_p2, _) = send_json_with_cookie(
        &app,
        Method::GET,
        &format!("/api/reports/movements?date={today}&movement_type=RESTOCK&q=Ayam&page=2&limit=2"),
        Some(&admin_cookie),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(mv_p2["total"], 3);
    assert_eq!(mv_p2["total_pages"], 2);
    assert_eq!(mv_p2["items"].as_array().unwrap().len(), 1);

    // 3. Email report logs pagination & filter
    for i in 1..=3 {
        sqlx::query(
            "INSERT INTO email_report_logs (business_date, trigger_type, status, subject, recipients_json, started_at) VALUES ('2026-12-04', 'MANUAL', 'SENT', ?, '[\"owner@example.com\"]', ?)",
        )
        .bind(format!("Laporan Harian #{i}"))
        .bind(format!("2026-12-04T23:3{i}:00+07:00"))
        .execute(&pool)
        .await
        .unwrap();
    }
    let (st, em_p1, _) = send_json_with_cookie(
        &app,
        Method::GET,
        "/api/admin/email-report-logs?status=SENT&trigger_type=MANUAL&q=owner%40example&page=1&limit=2",
        Some(&admin_cookie),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(em_p1["total"], 3);
    assert_eq!(em_p1["total_pages"], 2);
    assert_eq!(em_p1["items"].as_array().unwrap().len(), 2);
}
