# NotaDigital — Nasi Uduk 22 Kosambi - Mpok Indri

Aplikasi web POS & kontrol stok harian untuk **Nasi Uduk 22 Kosambi - Mpok Indri**, dibangun menggunakan **Rust (Axum + SQLx/SQLite)** dan **React (Vite + TypeScript + Tailwind CSS)** dengan tema warna hangat yang diturunkan dari logo usaha.

---

## Fitur Utama

### 1. Autentikasi Terpadu, RBAC & Keamanan
- **Unified Login** dengan hierarki hak akses bertingkat (`Pelayan` → `Kasir` → `Pemilik` → `Administrator`):
  - **Pelayan (`waiter`)**: Catat Nota saja.
  - **Kasir (`cashier`)**: Catat Nota + Kasir & Daftar Nota + cetak struk 58mm.
  - **Pemilik (`owner`)**: Catat Nota, Kasir, Menu & Stok (Buka/Tutup Toko), **Keuangan** (Pengeluaran & Modal/Untung Menu), **Laporan & Analitik**, serta Void nota `PAID`.
  - **Administrator (`admin`)**: Akses penuh termasuk **Admin (Kelola Pengguna, Riwayat Sesi, Log Keamanan, Konfigurasi Header/Footer Nota, Minimal Pembayaran, Pengaturan Laporan Email PDF)**, membuka akun terkunci, serta **Reset & Rollback Operasional Hari Ini**.
- **Session & Audit Keamanan**:
  - Password di-hash menggunakan **Argon2id** (dijalankan pada worker thread dengan concurrency guard).
  - Cookie sesi `HttpOnly; SameSite=Strict` (+ `Secure` saat `COOKIE_SECURE=true`), mencatat waktu `login_at`, `logout_at`, dan seluruh `auth_events` (berhasil, gagal, terkunci, dibuka).
  - **Proteksi Brute-Force**: akun terkunci otomatis setelah *N* percobaan gagal (`AUTH_MAX_FAILED_ATTEMPTS`), otomatis terbuka setelah `AUTH_LOCKOUT_MINUTES`, bisa dibuka lebih awal oleh Admin di UI, atau dibuka tanpa restart server via CLI `unlock-user`.
  - Header keamanan HTTP (`CSP`, `X-Frame-Options: DENY`, `X-Content-Type-Options: nosniff`, `Referrer-Policy`, `HSTS` saat HTTPS) dan proteksi CSRF berbasis `Origin` / `Sec-Fetch-Site`.

### 2. Siklus Operasional Toko (Buka / Tutup Toko & Reset Admin)
- **Buka Toko**: Pelayan dan Kasir otomatis diblokir (*Toko Belum Dibuka*) hingga Pemilik/Admin membuka toko hari ini sambil menginput stok awal.
- **Restock Tengah Hari**: Penambahan stok dapat dilakukan kapan saja selama toko berstatus buka.
- **Tutup Toko Terproteksi**:
  - Otomatis **ditolak** jika masih ada nota berstatus `UNPAID`.
  - **Stok Opname** bersifat opsional saat penutupan.
  - Dilindungi verifikasi hitungan matematika sederhana (`+` / `-`) untuk mencegah penutupan tidak sengaja.
  - Bersifat **final** (tidak bisa dibuka ulang secara normal di hari yang sama) dan otomatis mereset semua stok berjalan ke `0`.
- **Reset & Rollback Operasional Hari Ini (Khusus Admin)**:
  - Tombol **Reset Hari Ini** (dilindungi verifikasi matematika) untuk mengembalikan status operasional hari berjalan ke `BELUM DIBUKA`.
  - Secara otomatis membuat file backup SQL (`force-backup-{YYYYMMDD-HHMMSS}.sql`) di direktori `BACKUP_DIR` server **sebelum** menghapus data operasional hari ini (`store_days`, `orders`, `order_items`, `order_stock_deductions`, snapshot & pergerakan stok).
  - Jika pembuatan backup gagal, transaksi dibatalkan sepenuhnya tanpa menghapus data.
  - Data **Pengeluaran (`daily_expenses`)**, menu, master stok, pengguna, dan riwayat hari sebelumnya **tetap aman**.

### 3. Manajemen Multi-Stok, Menu, Harga & Import CSV
- **Entitas Stok Terpisah (`stock_items`)** dengan pemetaan **Multi-Stok (`menu_stock_requirements`)**:
  - Setiap menu terhubung ke **minimal 1 item stok** (mendukung menu paket yang mengonsumsi beberapa stok sekaligus).
  - Opsi otomatis membuat item stok sendiri (*self-stock*) saat menambahkan menu baru.
  - Ketersediaan menu dihitung otomatis dari item stok pembatas (*limiting stock*); jika salah satu komponen stok habis (`0`), menu otomatis tidak tersedia.
  - Penghapusan menu/stok yang memiliki histori nota otomatis diarsipkan (*soft-delete*) agar audit tetap utuh, dengan toggle tampilkan/pulihkan arsip.
- **Format Pemisah Ribuan Otomatis**: Input nominal harga (Tambah/Edit Menu) dan pengeluaran otomatis menampilkan pemisah ribuan format Indonesia (`.`, contoh: `25.000`).
- **Bulk Import CSV Menu**: Upload file CSV untuk tambah menu/harga massal (otomatis melewati nama menu yang sudah ada) lengkap dengan tombol unduh template CSV.

### 4. Saluran Penjualan (Extensible Sales Channels)
- Saluran penjualan disimpan di database (`sales_channels`) dengan 4 bawaan: **Regular**, **GoFood**, **GrabFood**, dan **ShopeeFood** (dapat ditambah/dikelola).
- Harga seragam di semua saluran.
- Pesanan dari saluran selain `Regular` (GoFood, GrabFood, ShopeeFood) **otomatis berstatus `PAID`**.
- **Pembatalan Nota (`VOIDED`)**: Kasir hanya dapat membatalkan nota `UNPAID`; pembatalan nota `PAID` hanya diizinkan untuk **Pemilik** dan **Administrator** (stok otomatis dikembalikan & tercatat di log audit).

### 5. Catat Nota (Pelayan), Kasir, Printer Thermal 58mm & Konfigurasi Struk
- **Pelayan**: Identitas pelayan (`@username`) tampil *read-only*, tersimpan di database, dan tercetak di struk; notifikasi *toast* mengambang yang hilang otomatis saat nota berhasil dicatat.
- **Kasir**: Pencetakan nota khusus di halaman Kasir; menekan **Tandai Lunas** membuka modal pembayaran (**Tunai** dengan kalkulator kembalian otomatis & tombol nominal cepat *Uang Pas / 20rb / 50rb / 100rb*, atau **QRIS** konfirmasi manual), lalu menampilkan pilihan cepat untuk langsung cetak atau lewati. Metode bayar (`Tunai` / `QRIS`), nominal tunai, dan kembalian otomatis tercetak pada struk 58mm ESC/POS serta terpisah di **Laporan Harian** (**Tunai / Laci Kasir** vs **QRIS** vs **Platform / Lainnya**) dan ekspor CSV (`0011_order_payments.sql`).
- **Ubah Nota Belum Bayar (`UNPAID`) & Riwayat Perubahan (`0010_order_edit_logs.sql`):**
  - Kasir, Pemilik, dan Admin dapat langsung mengubah item, jumlah, catatan item, nama pelanggan, dan catatan nota pada nota `UNPAID` tanpa perlu membuat nota baru & membatalkan nota lama.
  - Penyesuaian stok dihitung secara **net delta** atomik (tanpa menggelembungkan `voided_qty` dan tanpa gagal stok saat item lama tidak berubah), mempertahankan *price snapshot* item lama, mensyaratkan promo/voucher dihapus terlebih dahulu sebelum edit, serta dilengkapi proteksi konflik versi (`edit_version`) saat edit maupun bayar.
  - Setiap perubahan otomatis tercatat di **Riwayat Perubahan** (`order_edit_logs`) lengkap dengan pelaku, waktu, ringkasan perubahan item/total, dan alasan opsional.
- **Printer Bluetooth 58mm Tanpa Dialog (Android — Iware X583)**:
  - Formatter ESC/POS 32 karakter/baris dengan koneksi **Web Bluetooth (BLE)** (*pair* 1× di awal shift, cetak berikutnya langsung keluar tanpa dialog browser).
  - Dilengkapi dukungan **RawBT Android (58mm)** dan **Browser Print Preview** (`58mm`, `80mm`, `A4`).
- **Konfigurasi Header, Footer & Bagian Ulasan Nota (Khusus Admin):**
  - Admin dapat mengatur teks **Header Nota** (multi-baris, maks. 8 baris / 300 karakter) dan **Footer Nota** (opsional, multi-baris) langsung dari tab **Admin → Header & Footer Nota** tanpa perlu compile ulang aplikasi.
  - Pengaturan gaya baris pertama header: **Cetak Tebal (Bold + Double-Strike)** dan **Ukuran Font ESC/POS** (`Normal 1x1`, `Tinggi 1x2`, `Lebar 2x1`, `Besar 2x2`) lengkap dengan live preview 58mm.
  - **Bagian Ulasan Pelanggan (`0009_receipt_review_section.sql`):** Toggle QR Review (mis. Google Maps / IG / WhatsApp, maks. 200 karakter URL) di bawah footer struk `PAID`. Saat aktif, pemberian voucher otomatis & manual **otomatis dijeda** agar struk 58mm tidak mencetak 2 QR (penukaran voucher lama tetap berjalan normal).

### 6. Keuangan Toko: Pengeluaran & Modal/Untung per Menu (Tab Khusus Pemilik & Admin)
- **Pengeluaran Harian**: Pemilik dan Admin dapat mencatat, mengedit, dan menghapus pengeluaran kapan saja (`BELUM BUKA`, `BUKA`, maupun `TUTUP`) dengan pemilihan **tanggal bebas (`business_date`)**.
- **Sinkronisasi Otomatis Hari Tutup**: Perubahan pengeluaran pada hari yang sudah ditutup otomatis memperbarui `total_expenses` dan `net_profit` di `store_days`.
- **Kategori Pengeluaran Dinamis (`expense_categories`)**: Kategori dapat ditambah, diubah nama (otomatis memperbarui label pada catatan pengeluaran), dan dinonaktifkan tanpa menghapus histori.
- **Grafik Perbandingan Persentase Kategori**: Visualisasi *stacked bar* dan rincian persentase per kategori pengeluaran beserta input nominal berpemisah ribuan.
- **Modal & Untung per Menu (`Keuangan → Modal`, `0013_menu_cost_and_profit.sql`)**: Pemilik/Admin dapat mengisi **Modal (Rp)** atau **Untung (Rp)** untuk setiap **menu satuan** (`untung = harga_jual - modal`), sementara menu kombinasi/paket dihitung otomatis dari modal komponen penyusunnya (`menu_stock_requirements`). Nota baru menyimpan *cost snapshot* per item (`unit_cost_snapshot`), sedangkan nota lama otomatis memakai modal menu saat ini sebagai perkiraan. Kasir dan Pelayan tidak pernah melihat data modal maupun untung.

### 7. Promo Diskon Berbasis Kuota & Jadwal (Tab Khusus Pemilik & Admin)
- **Konfigurasi Promo (Tab `Promo` untuk Pemilik & Admin):**
  - Mendukung potongan **Nominal (`FIXED` Rp)** maupun **Persentase (`PERCENT` % + batas maksimal Rp)**, minimal belanja, rentang tanggal & jam (`start_at`–`end_at`), jadwal berulang per hari/jam (`promotion_schedules` untuk *Happy Hour*, *Sarapan Pagi*, *Jumat Berkah*), dan pembatasan saluran (`Khusus Regular` atau semua channel).
  - **Kuota Pelanggan Terbatas (`quota_limit > 0`, wajib diisi):** Setiap promo wajib memiliki batas kuota anggaran (mis. *"Promo 50 Pelanggan Pertama"*) yang dijaga secara atomik $O(1)$ (`used_count < quota_limit`) melalui tabel terpisah `applied_promotions` (kuota otomatis kembali jika promo dihapus atau nota dibatalkan/`VOIDED`, dengan histori tetap tersimpan sebagai `VOIDED`).
- **Penerapan Kasir, Batas Diskon & Minimal Pembayaran (`0012_payment_settings.sql`):** Kasir menerapkan/menghapus promo pada nota `UNPAID` tepat sebelum menekan **Tandai Lunas**; rekap total diskon & pemakaian promo/voucher tampil di **Laporan Harian**. Admin dapat mengatur **Minimal Bayar Tunai** dan **Minimal Bayar QRIS** (default `Rp 1` jika tidak diset). Promo atau voucher (tunggal maupun *stacked*) yang membuat sisa tagihan di bawah batas minimal tersebut otomatis ditolak, dan pembayaran Tunai/QRIS divalidasi sesuai minimal masing-masing cara bayar.
- **Voucher Kunjungan Berikutnya (Tab `Promo → Voucher`, `0008_vouchers.sql`):**
  - **Pemberian saat Bayar (`PAID`):** Voucher diterbitkan (otomatis saat `Tandai Lunas` atau manual) berdasarkan syarat minimal subtotal & kuota pemberian tanpa memotong nota hari ini, lalu tercetak di bawah footer struk 58mm dalam format **Teks Biasa**, **QR Code** (`GS ( k`), atau **Barcode CODE128** (`GS k`), mendukung kode **Static** maupun **Dynamic** (`{RAND6}`, `{DATE}`, `{SEQ4}`).
  - **Penukaran & Pemindai Kamera:** Pada kunjungan berikutnya, Kasir memindai QR/Barcode voucher via kamera HP Android (`BarcodeDetector` + fallback foto/ketik manual) pada nota `UNPAID`; potongan otomatis diterapkan dan dapat digabung (*stack*) dengan Promo Diskon. Pembatalan nota (`VOIDED`) otomatis memulihkan voucher yang ditukar.

### 8. Laporan Harian, Analitik Performa & Email PDF Harian
- **Laporan Harian**: Navigasi stepper tanggal (`<` / `>` / Hari Ini), rekap omzet lunas, belum bayar, void, pengeluaran, **Untung Penjualan** (`Omzet Lunas - Total Modal Menu`) yang dipisahkan dari **Arus Kas Bersih** (`Omzet Lunas - Pengeluaran Harian`), kolom **Modal & Untung** per menu, **Rekap Promo & Voucher** (terpisah dengan drill-down nota berdiskon), rekonsiliasi stok (awal/restock/terjual/selisih opname fisik), drill-down riwayat mutasi stok, tombol **Kirim Email Sekarang** (Pemilik & Admin), serta **Export CSV** (mencakup ringkasan **Total Diskon**, **Total Modal Menu**, **Untung Penjualan**, **Arus Kas Bersih**, tabel **Penjualan per Menu**, dan kolom **Diskon (Rp)** per nota).
- **Laporan & Analisa Harian PDF via Email (`0014_daily_email_reports.sql`, Tab `Admin → Laporan Email`)**:
  - Penjadwal otomatis in-process berbasis **jam WIB (`+07:00`)** (default **`23:30 WIB`**, dapat diaktifkan/diubah Admin) dengan proteksi anti-duplikat per hari dan *retry* terbatas untuk gangguan SMTP sementara.
  - Kredensial SMTP disimpan aman hanya pada file environment server (`/etc/nota-digital.env`, tidak pernah masuk database), mendukung **STARTTLS (587)** dan **Implicit TLS (465)**, lengkap dengan pengaturan multi-penerima (maks. 10), tombol **Kirim Tes**, dan tabel riwayat pengiriman.
  - Melampirkan **PDF A4** lengkap (Ringkasan Keuangan & Untung, Analisa Singkat vs kemarin & rata-rata 7 hari aktif, jam ramai WIB, top menu, peringatan modal/rugi `!!!`/selisih stok, serta tabel Channel, Menu & Untung, Promo Instan, Voucher, Pengeluaran, dan Rekonsiliasi Stok). Pada hari libur tanpa aktivitas/transaksi, tetap mengirim email pemberitahuan singkat tanpa lampiran PDF.
- **Analitik Performa**: Filter rentang waktu (`Hari Ini`, `Mingguan`, `Bulan Ini`, `Pilih Rentang` maks. 3 bulan), kartu KPI **Untung Penjualan**, **Arus Kas Bersih**, dan **Total Diskon Diberikan** (Rp, jumlah nota lunas, % dari omzet sebelum diskon) beserta rincian terpisah **Promo Instan** vs **Voucher**, modal & untung pada **Menu Terlaris / Kurang Laris**, proporsi saluran penjualan, grafik tren ganda (Pendapatan vs Pengeluaran), variansi stok, jam sibuk, hari tersibuk, serta **interval pembuatan nota per user**.

---

## Struktur Proyek

```text
application/
├── backend/
│   ├── migrations/              # Embedded SQLite migrations (0001..0014, LF-only)
│   ├── src/
│   │   ├── auth.rs              # Argon2id, session cookies, lockout, CLI unlock
│   │   ├── db.rs                # SQLite WAL pool, schema & optional sample seeding
│   │   ├── handlers/            # auth, admin, store, stocks, menu, channels, orders, expenses, reports
│   │   └── main.rs / lib.rs     # Axum router, security headers, graceful shutdown
│   └── tests/api_integration.rs # Integration & security regression tests
├── frontend/
│   ├── public/logo.jpeg         # Logo usaha Nasi Uduk 22 Kosambi - Mpok Indri
│   └── src/
│       ├── pages/               # Login, Waiter, Cashier, MenuStock, Expenses, DailyReport, AdminUsers
│       ├── components/          # BottomSheet, ReceiptPrintView, ToastContainer
│       └── utils/               # thermalPrinter.ts (ESC/POS BLE/RawBT), format.ts
├── deploy/
│   └── nota-digital.service     # Hardened non-root systemd unit
├── Dockerfile                   # Multi-stage container image
├── Dockerfile.linux-static      # Static x86_64-unknown-linux-musl release bundle
├── docker-compose.yml
└── LICENSE                      # GNU AGPLv3
```

---

## Prasyarat

- **Rust** (`rustup`, `cargo`, `rustc` — di Windows menggunakan `stable-x86_64-pc-windows-gnu` atau MSVC Build Tools)
- **Node.js** 20+ & **npm**
- *(Opsional untuk build rilis Linux statis)* **Podman** atau **Docker**

---

## Cara Menjalankan

### 1. Mode Development (Backend + Frontend terpisah)

**Terminal 1 — Jalankan Rust Backend (port 3000):**
```powershell
cd backend
$env:ADMIN_USERNAME="admin"
$env:ADMIN_PASSWORD="password-dev-anda"
$env:SEED_SAMPLE_DATA="true"   # opsional, hanya jika ingin contoh menu/stok
cargo run
```

**Terminal 2 — Jalankan React Frontend (port 5173):**
```powershell
cd frontend
npm install
npm run dev
```
Buka browser di `http://localhost:5173`. Request `/api/*` otomatis di-proxy ke `http://127.0.0.1:3000`.

### 2. Mode Production Lokal (Single Server)

```powershell
cd frontend && npm run build
cd ../backend && cargo run --release
```
Server Axum melayani API `/api/*` sekaligus file statis dari `../frontend/dist`.

### 3. Deployment VPS Linux Tanpa Docker (Static `musl` + `systemd` + Caddy HTTPS)

Build arsip biner statis `x86_64-unknown-linux-musl` di mesin lokal (menggunakan Podman atau Docker):
```bash
podman build --platform linux/amd64 -f Dockerfile.linux-static -t nota-digital-static:latest .
```

Ekstrak isi bundle (`/nota-digital-backend`, `/static`, `/nota-digital.service`) ke `/opt/nota-digital` di server Linux:
1. Buat user sistem non-root `nota-digital`, direktori data `/opt/nota-digital/data`, dan direktori backup `/opt/nota-digital/backups` (`chown nota-digital:nota-digital`, `chmod 750`).
2. Simpan kredensial admin di `/etc/nota-digital.env` (`chown root:nota-digital`, `chmod 640`):
   ```ini
   ADMIN_USERNAME=nama-admin-anda
   ADMIN_PASSWORD=password-kuat-anda
   ```
3. Pasang unit [deploy/nota-digital.service](deploy/nota-digital.service) ke `/etc/systemd/system/nota-digital.service` lalu jalankan `systemctl enable --now nota-digital`.
4. Pasang **Caddy** sebagai reverse proxy HTTPS otomatis ke `127.0.0.1:3000` dengan meneruskan IP klien:
   ```caddy
   domain-anda.web.id {
       encode zstd gzip
       reverse_proxy 127.0.0.1:3000 {
           header_up X-Real-IP {remote_host}
       }
   }
   ```

---

## Variabel Lingkungan (Backend)

| Variabel | Default | Keterangan |
| :--- | :--- | :--- |
| `HOST` | `0.0.0.0` | Alamat bind HTTP (`127.0.0.1` di belakang Caddy) |
| `PORT` | `3000` | Port HTTP server |
| `DATABASE_URL` | `sqlite://data/nota_digital.db?mode=rwc` | Lokasi file database SQLite |
| `STATIC_DIR` | `../frontend/dist` | Lokasi hasil build frontend |
| `BACKUP_DIR` | `backups` | Direktori penyimpanan `force-backup-{timestamp}.sql` saat Admin mereset hari |
| `TZ` | `Asia/Jakarta` | Zona waktu operasional & pelaporan harian |
| `ADMIN_USERNAME` | `admin` | Username akun Administrator bawaan |
| `ADMIN_PASSWORD` | *(wajib diisi)* | Password akun Administrator bawaan (di-hash Argon2id saat startup) |
| `AUTH_MAX_FAILED_ATTEMPTS` | `5` | Jumlah salah password berturut-turut sebelum akun dikunci (`3` pada unit produksi) |
| `AUTH_LOCKOUT_MINUTES` | `15` | Durasi kunci otomatis dalam menit (`0` = terkunci hingga dibuka Admin) |
| `SESSION_TTL_HOURS` | `12` | Masa berlaku sesi login dalam jam |
| `SESSION_RETENTION_DAYS` | `30` | Lama simpan riwayat login/logout yang sudah kedaluwarsa atau logout dalam hari (`7–365`; sesi aktif tidak pernah dihapus) |
| `AUTH_EVENTS_RETENTION_DAYS` | `30` | Lama simpan log keamanan (`auth_events`) dalam hari (`7–365`) |
| `COOKIE_SECURE` | `false` | Set `true` saat berjalan di belakang HTTPS (Caddy) |
| `SEED_SAMPLE_DATA` | `false` | Set `true` hanya untuk mengisi contoh menu & stok saat database kosong |
| `SMTP_HOST` | *(kosong / nonaktif)* | Host server SMTP untuk laporan PDF harian (mis. `smtp.gmail.com`) |
| `SMTP_PORT` | `587` | Port server SMTP (`587` untuk STARTTLS, `465` untuk Implicit TLS) |
| `SMTP_TLS_MODE` | *otomatis dari port* | Mode enkripsi SMTP: `starttls` atau `implicit` |
| `SMTP_USERNAME` | *(kosong)* | Akun SMTP pengirim (mis. alamat Gmail) |
| `SMTP_PASSWORD` | *(kosong)* | Sandi SMTP / Gmail App Password 16 digit (hanya di `.env`) |
| `SMTP_FROM` | *mengikuti `SMTP_USERNAME`* | Alamat email pengirim pada header `From` |
| `SMTP_FROM_NAME` | `NotaDigital - Nasi Uduk 22 Kosambi` | Nama pengirim yang tampil di kotak masuk penerima |

### Membuka Kunci Akun Tanpa Restart Server (CLI)

Jika akun (termasuk Administrator) terkunci karena batas gagal login dan ingin dibuka lebih awal tanpa me-restart server:

```bash
sudo -u nota-digital \
  DATABASE_URL=sqlite:///opt/nota-digital/data/nota_digital.db?mode=rwc \
  /opt/nota-digital/nota-digital-backend unlock-user <username>
```

---

## Menjalankan Pengujian

**Backend Integration & Security Tests (SQLite in-memory):**
```powershell
cd backend
cargo test
```

**Frontend Type-check & Production Build:**
```powershell
cd frontend
npm run build
```

---

## Versioning, Rilis & Rollback

Proyek ini menggunakan **Semantic Versioning (`MAJOR.MINOR.PATCH`)** dengan sumber kebenaran di `backend/Cargo.toml` (dan `frontend/package.json`).

- **Versi & Git SHA tertanam saat compile (`backend/build.rs`):**
  - CLI: `nota-digital-backend --version` → `nota-digital-backend 1.0.0 (<git_sha>)`
  - Health API: `GET /api/health` → `{"status":"ok","version":"1.0.0","git_sha":"<git_sha>"}`
  - Ditampilkan di footer halaman Login dan header halaman Admin.
- **Snapshot / Pre-release vs Rilis Stabil:**
  - Snapshot / uji coba: gunakan label SemVer pre-release (mis. `1.1.0-rc.1`) dan publish sebagai GitHub Pre-release.
  - Rilis produksi: naikkan versi di `Cargo.toml` & `package.json`, jalankan `cargo test` agar `Cargo.lock` tersinkronisasi, merge PR ke `main`, lalu buat tag Git `vX.Y.Z` & GitHub Release dengan arsip `nota-digital-vX.Y.Z-linux-amd64.tar.gz`.
- **Rollback di VPS (`/opt/nota-digital/releases/`):**
  - Setiap deploy menyimpan salinan rilis di `/opt/nota-digital/releases/vX.Y.Z/` beserta backup database online `/opt/nota-digital/backups/nota_digital.db.pre-deploy-vX.Y.Z-YYYYMMDD-HHMMSS`.
  - Untuk rollback versi yang tidak menambah migrasi DB, cukup ganti biner & `static/` dari folder `releases/vX.Y.Z/` lalu restart `nota-digital`. Jika rollback melewati migrasi SQLx baru, pulihkan juga file backup SQLite sebelum deploy versi tersebut.

---

## Lisensi

Proyek ini dilisensikan di bawah **GNU Affero General Public License v3.0 (AGPL-3.0)** — lihat file [LICENSE](LICENSE) untuk detail lengkap.
