use std::collections::HashMap;

use axum::{
    extract::{Path, State},
    Json,
};
use sqlx::{FromRow, SqliteConnection};

use crate::{
    auth::{AuthUser, Role},
    db::{begin_write_tx, now_iso},
    error::{AppError, AppResult},
    models::{
        ComboMenuCostItem, MenuCostSummaryCounts, MenuCostsResponse, SingleMenuCostItem,
        UpdateMenuCostRequest,
    },
    AppState,
};

const MAX_MENU_COST: i64 = 100_000_000;

#[derive(Debug, Clone)]
pub struct EffectiveMenuCost {
    pub is_combo: bool,
    pub cost_price: Option<i64>,
    pub missing_components: Vec<String>,
}

#[derive(Debug, FromRow)]
struct MenuCostBaseRow {
    id: i64,
    name: String,
    category: String,
    price: i64,
    is_active: i64,
    cost_price: Option<i64>,
}

#[derive(Debug, FromRow)]
struct MenuStockReqRow {
    menu_item_id: i64,
    stock_item_id: i64,
    qty_per_unit: i64,
    stock_name: String,
}

#[derive(Debug, Clone)]
struct SingleCandidate {
    menu_id: i64,
    is_active: i64,
    qty_per_unit: i64,
    cost_price: Option<i64>,
}

fn is_better_single_candidate(cand: &SingleCandidate, current: &SingleCandidate) -> bool {
    let cand_key = (
        cand.is_active,
        i64::from(cand.qty_per_unit == 1),
        i64::from(cand.cost_price.is_some()),
        -cand.menu_id,
    );
    let cur_key = (
        current.is_active,
        i64::from(current.qty_per_unit == 1),
        i64::from(current.cost_price.is_some()),
        -current.menu_id,
    );
    cand_key > cur_key
}

/// Resolves effective unit cost for all menus (including inactive ones for legacy order fallback).
/// Single menus (`req_count <= 1`) use their own `cost_price`.
/// Combo menus (`req_count > 1`) ignore `menu_items.cost_price` and sum component single-menu costs;
/// if any component is missing a single menu or has `NULL` cost, the combo resolves to `None`.
pub async fn resolve_effective_menu_costs_conn(
    conn: &mut SqliteConnection,
) -> AppResult<HashMap<i64, EffectiveMenuCost>> {
    let menus: Vec<MenuCostBaseRow> = sqlx::query_as(
        "SELECT id, name, category, price, is_active, cost_price FROM menu_items",
    )
    .fetch_all(&mut *conn)
    .await?;

    let reqs: Vec<MenuStockReqRow> = sqlx::query_as(
        r#"
        SELECT r.menu_item_id, r.stock_item_id, r.qty_per_unit, s.name AS stock_name
        FROM menu_stock_requirements r
        INNER JOIN stock_items s ON s.id = r.stock_item_id
        ORDER BY r.menu_item_id ASC, r.id ASC
        "#,
    )
    .fetch_all(&mut *conn)
    .await?;

    let mut reqs_by_menu: HashMap<i64, Vec<MenuStockReqRow>> = HashMap::new();
    for r in reqs {
        reqs_by_menu.entry(r.menu_item_id).or_default().push(r);
    }

    // Build deterministic mapping stock_item_id -> best single menu
    let mut single_by_stock: HashMap<i64, SingleCandidate> = HashMap::new();
    for m in &menus {
        let Some(menu_reqs) = reqs_by_menu.get(&m.id) else {
            continue;
        };
        if menu_reqs.len() == 1 {
            let r = &menu_reqs[0];
            let cand = SingleCandidate {
                menu_id: m.id,
                is_active: m.is_active,
                qty_per_unit: r.qty_per_unit,
                cost_price: m.cost_price,
            };
            match single_by_stock.get(&r.stock_item_id) {
                Some(existing) if !is_better_single_candidate(&cand, existing) => {}
                _ => {
                    single_by_stock.insert(r.stock_item_id, cand);
                }
            }
        }
    }

    let mut resolved = HashMap::with_capacity(menus.len());
    for m in &menus {
        let menu_reqs = reqs_by_menu.get(&m.id);
        let req_count = menu_reqs.map_or(0, Vec::len);
        if req_count <= 1 {
            resolved.insert(
                m.id,
                EffectiveMenuCost {
                    is_combo: false,
                    cost_price: m.cost_price,
                    missing_components: Vec::new(),
                },
            );
            continue;
        }

        let mut total_cost: i64 = 0;
        let mut missing_components: Vec<String> = Vec::new();
        if let Some(components) = menu_reqs {
            for comp in components {
                match single_by_stock.get(&comp.stock_item_id) {
                    Some(single) => match single.cost_price {
                        Some(c) => {
                            let q = single.qty_per_unit.max(1);
                            let scaled = (i128::from(c) * i128::from(comp.qty_per_unit)
                                + i128::from(q / 2))
                                / i128::from(q);
                            total_cost = total_cost.saturating_add(
                                i64::try_from(scaled).unwrap_or(i64::MAX),
                            );
                        }
                        None => missing_components.push(comp.stock_name.clone()),
                    },
                    None => missing_components.push(comp.stock_name.clone()),
                }
            }
        }

        let cost_price = if missing_components.is_empty() {
            Some(total_cost)
        } else {
            None
        };
        resolved.insert(
            m.id,
            EffectiveMenuCost {
                is_combo: true,
                cost_price,
                missing_components,
            },
        );
    }

    Ok(resolved)
}

pub async fn list_menu_costs(
    auth: AuthUser,
    State(state): State<AppState>,
) -> AppResult<Json<MenuCostsResponse>> {
    auth.require_roles(&[Role::Owner, Role::Admin])?;

    let mut tx = state.pool.begin().await?;
    let menus: Vec<MenuCostBaseRow> = sqlx::query_as(
        "SELECT id, name, category, price, is_active, cost_price FROM menu_items ORDER BY is_active DESC, category ASC, name ASC",
    )
    .fetch_all(&mut *tx)
    .await?;
    let resolved = resolve_effective_menu_costs_conn(&mut tx).await?;
    tx.commit().await?;

    let mut single_menus = Vec::new();
    let mut combo_menus = Vec::new();
    let mut total_single_active = 0_i64;
    let mut configured_single_active = 0_i64;
    let mut unset_single_active = 0_i64;

    for m in menus {
        let eff = resolved.get(&m.id);
        let is_combo = eff.is_some_and(|e| e.is_combo);
        if is_combo {
            let computed_cost_price = eff.and_then(|e| e.cost_price);
            let computed_profit = computed_cost_price.map(|c| m.price.saturating_sub(c));
            let missing_components = eff
                .map(|e| e.missing_components.clone())
                .unwrap_or_default();
            combo_menus.push(ComboMenuCostItem {
                menu_item_id: m.id,
                name: m.name,
                category: m.category,
                price: m.price,
                is_active: m.is_active,
                computed_cost_price,
                computed_profit,
                missing_components,
            });
        } else {
            if m.is_active == 1 {
                total_single_active += 1;
                if m.cost_price.is_some() {
                    configured_single_active += 1;
                } else {
                    unset_single_active += 1;
                }
            }
            let unit_profit = m.cost_price.map(|c| m.price.saturating_sub(c));
            single_menus.push(SingleMenuCostItem {
                menu_item_id: m.id,
                name: m.name,
                category: m.category,
                price: m.price,
                is_active: m.is_active,
                cost_price: m.cost_price,
                unit_profit,
            });
        }
    }

    Ok(Json(MenuCostsResponse {
        single_menus,
        combo_menus,
        summary: MenuCostSummaryCounts {
            total_single_active,
            configured_single_active,
            unset_single_active,
        },
    }))
}

pub async fn update_menu_cost(
    auth: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(req): Json<UpdateMenuCostRequest>,
) -> AppResult<Json<SingleMenuCostItem>> {
    auth.require_roles(&[Role::Owner, Role::Admin])?;

    if let Some(cost) = req.cost_price {
        if !(0..=MAX_MENU_COST).contains(&cost) {
            return Err(AppError::Validation(format!(
                "Modal menu harus antara Rp 0 hingga Rp {MAX_MENU_COST}"
            )));
        }
    }

    let now = now_iso();
    let mut tx = begin_write_tx(&state.pool).await?;

    let menu: Option<MenuCostBaseRow> = sqlx::query_as(
        "SELECT id, name, category, price, is_active, cost_price FROM menu_items WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some(menu) = menu else {
        return Err(AppError::NotFound(format!("Menu #{id} tidak ditemukan")));
    };

    let (req_count,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM menu_stock_requirements WHERE menu_item_id = ?")
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;

    if req_count > 1 {
        return Err(AppError::Validation(
            "Modal menu paket dihitung otomatis dari menu satuan penyusunnya.".into(),
        ));
    }

    sqlx::query("UPDATE menu_items SET cost_price = ?, updated_at = ? WHERE id = ?")
        .bind(req.cost_price)
        .bind(&now)
        .bind(id)
        .execute(&mut *tx)
        .await?;

    tx.commit().await?;

    tracing::info!(
        actor = %auth.username,
        menu_item_id = id,
        old_cost = ?menu.cost_price,
        new_cost = ?req.cost_price,
        "menu cost updated"
    );

    let unit_profit = req.cost_price.map(|c| menu.price.saturating_sub(c));
    Ok(Json(SingleMenuCostItem {
        menu_item_id: menu.id,
        name: menu.name,
        category: menu.category,
        price: menu.price,
        is_active: menu.is_active,
        cost_price: req.cost_price,
        unit_profit,
    }))
}
