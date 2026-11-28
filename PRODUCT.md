# Product

<!-- impeccable:product-schema 1 -->

## Platform

web

## Users

- **Primary (shift-time, high-frequency):** Warung staff on Android phones during busy shifts — **Pelayan (`waiter`)** recording orders and **Kasir (`cashier`)** editing unpaid orders, applying promos/vouchers, settling payment, and printing 58mm thermal receipts.
- **Secondary (oversight & configuration):** **Pemilik (`owner`)** and **Administrator (`admin`)** monitoring daily stock reconciliation, expenses, promos/vouchers, and profit/analytics from phone or desktop.
- **Future audiences (planned direction, not yet built):** Multi-branch staff, external warung operators onboarding as SaaS tenants, and remote customers ordering directly from a warung without third-party delivery apps.

## Product Purpose

NotaDigital is a web-based POS and daily stock-control application built for **Nasi Uduk 22 Kosambi - Mpok Indri**. It exists to eliminate order-taking friction, prevent stock and revenue leakage across busy shifts, and give warung owners accurate daily profit and inventory visibility without monthly POS subscription fees.

Success means:
- Staff can create, adjust, settle, and print an order in seconds on an Android phone during rush hour.
- Every portion sold, edited, voided, or restocked reconciles cleanly against physical stock at store close.
- Longer term, warungs can operate independently — including taking direct remote customer orders without giving up ~20% commission to third-party delivery platforms (GoFood/GrabFood) — and eventually onboard as tenants on a shared platform.

## Positioning

Unlike generic SaaS POS apps or high-commission delivery marketplaces, NotaDigital combines:
- **Warung-native multi-stock control:** Menu items map to one or more underlying daily stock items (`stock_items` + `menu_stock_requirements`), with strict daily open/close lifecycles and end-of-day stock reconciliation.
- **Zero-install Android mobile-web + silent 58mm BLE printing:** Runs in a standard phone browser and prints directly to Bluetooth thermal printers (Iware X583) via Web Bluetooth (plus RawBT/browser fallback) with no native app store dependency.
- **Self-hosted ownership & strict anti-leakage auditability:** Runs on a lightweight VPS (`Rust/Axum + SQLite`) with full data ownership, waiter attribution, edit/void audit trails, closed-day locks, and role-based permissions.
- **Commission-free direct ordering vision (planned):** Designed to evolve toward helping warungs capture remote customer orders directly instead of paying ~20% platform margins, and potentially serving multiple warungs as a multi-tenant SaaS platform.

## Operating Context

- **Environment:** Active Indonesian street/neighborhood warung operating across dim evening and bright outdoor lighting, often during fast-paced dinner/morning rushes.
- **Devices & Hardware:** Android smartphones (one-handed mobile browser use), 58mm Bluetooth thermal printer (Iware X583, 32 characters/line), phone camera for QR/barcode voucher scanning, plus desktop browsers for owner/admin review.
- **Daily Rituals:**
  1. Owner/Admin opens the store day with initial stock counts (`OPEN`).
  2. Pelayan creates `UNPAID` regular orders (or auto-`PAID` delivery-channel orders); Kasir edits unpaid orders if customers change items, applies quota promos or redeems customer vouchers, settles payment (`PAID`), and prints a 58mm receipt (with optional QR voucher or Google Review QR).
  3. Owner/Admin logs daily expenses anytime (independent of store open/close status), reviews daily reports/analytics, and closes the day (`CLOSED`) only when zero `UNPAID` orders remain.
- **Terminology:** UI and receipts are strictly in natural, plain Indonesian (*Nota*, *Kasir*, *Pelayan*, *Stok*, *Buka/Tutup Toko*, *Lunas*, *Belum Bayar*, *Dibatalkan*, *Pengeluaran*, *Promo*, *Voucher*).

## Capabilities and Constraints

- **Confirmed live capabilities (v1.1.0 live + v1.1.1-SNAPSHOT in progress):**
  - Unified RBAC authentication (`waiter`, `cashier`, `owner`, `admin`), Argon2id hashing, brute-force lockout, session & auth event audit logs.
  - Daily store open/close lifecycle + admin-only force-reset with mandatory pre-reset SQL backup.
  - Multi-stock inventory mapping, mid-day restock, soft-delete archiving, CSV bulk menu import.
  - Extensible sales channels (`Regular`, `GoFood`, `GrabFood`, `ShopeeFood` auto-paid).
  - In-place editing of `UNPAID` orders with atomic net-delta stock adjustment, `edit_version` concurrency guard, and `order_edit_logs` history (`v1.1.1-SNAPSHOT`).
  - Quota-based Promotions (separate domain from Vouchers), Vouchers (issued on `PAID` receipts, redeemed on future `UNPAID` orders via camera QR/barcode scanner or manual code), and Receipt Review QR section (pauses voucher issuance while active to avoid dual QR codes on 58mm paper).
  - Expenses with dynamic categories and free `business_date` selection; Daily Report, Stock Reconciliation, CSV Export, and Performance Analytics.
- **Technical & operational constraints:**
  - Single-binary Rust + SQLite backend running on a constrained VPS (1 vCPU / ~956 MiB RAM); migrations must be strictly additive-only (live production data) and LF-only.
  - 58mm thermal receipt width is strictly 32 characters/line; all UI and receipt timestamps use compact `dd-MM-yyyy HH:mm:ss` (19 chars).
  - All Rupiah currency inputs use Indonesian `.` thousands separators.
  - Promotions (instant discount before payment) and Vouchers (issued after payment for future visits) remain strictly separate domains.
- **Explicitly undecided / future scope (do not fabricate as shipped):**
  - Multi-tenant SaaS architecture (tenant isolation, billing, onboarding).
  - Direct commission-free remote customer ordering (customer-facing menu, delivery/pickup logistics, payment flow).

## Brand Commitments

- **Business Name:** Nasi Uduk 22 Kosambi - Mpok Indri (app name: **NotaDigital**).
- **Voice:** Clear, direct, warm, and non-technical Indonesian suitable for everyday warung staff.
- **Existing Assets:** Business logo at `frontend/public/logo.jpeg`.

## Evidence on Hand

- Live production deployment (`v1.1.0`) serving real daily warung operations on BiznetGIO VPS.
- Business logo asset: `frontend/public/logo.jpeg`.
- Real menu/stock/receipt workflows and integration test suite in `backend/tests/api_integration.rs`.
- **Absences (do not fabricate):** No published customer testimonials, press quotes, SaaS pricing tiers, or third-party benchmarks exist yet.

## Product Principles

1. **Speed during rush hour:** Every shift-time action (take order, edit unpaid nota, apply discount, settle, print) should take minimal taps with zero unnecessary typing or modal friction.
2. **Stock and financial truth by default:** Inventory deltas, price snapshots, promo/voucher quotas, and closed-day locks must remain atomically consistent so owners can trust daily profit and stock numbers.
3. **Zero-ambiguity Indonesian UX:** Labels, status badges, totals, and errors must be immediately understandable to non-technical warung staff on a phone screen.
4. **Hardware and paper discipline:** Every receipt, QR/barcode, and timestamp must respect real 58mm (32-char) thermal paper and Android Web Bluetooth constraints.
5. **Preserve independence, prepare for scale:** Keep single-warung self-hosted operation lean and reliable while keeping data models clean enough to support direct remote ordering and future multi-tenant expansion.

## Accessibility & Inclusion

- **One-handed Android ergonomics:** Generous tap targets (minimum 40–44px height), thumb-reachable bottom sheets/actions, and safe-area bottom padding for Android gesture navigation.
- **Challenging lighting readability:** High contrast for prices, item quantities, stock availability, and order statuses in both dim evening and bright outdoor warung environments.
- **Plain language:** Clear, non-jargon Indonesian copy and explicit error/confirmation messages for non-technical staff.
