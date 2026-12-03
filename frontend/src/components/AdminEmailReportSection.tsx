import { useCallback, useEffect, useId, useMemo, useState } from 'react';
import {
  AlertTriangle,
  CheckCircle2,
  Clock,
  FileText,
  Mail,
  Plus,
  RefreshCw,
  Save,
  Search,
  Send,
  Server,
  Trash2,
  X,
  XCircle,
} from 'lucide-react';
import { api } from '../api/client';
import { PaginationBar } from './PaginationBar';
import type { EmailReportLogItem, EmailReportSettingsResponse } from '../types';
import { formatDateTimeSeconds } from '../utils/format';

interface AdminEmailReportSectionProps {
  onError: (msg: string | null) => void;
  onNotice: (msg: string | null) => void;
}

const MAX_RECIPIENTS = 10;
const BASIC_EMAIL_REGEX = /^[^\s@,;<>]+@[^\s@,;<>]+\.[^\s@,;<>]+$/;

function formatYmdToDmy(ymd: string): string {
  const parts = ymd.trim().split('-');
  if (parts.length !== 3) return ymd;
  return `${parts[2]}-${parts[1]}-${parts[0]}`;
}

function formatAttachmentMeta(log: EmailReportLogItem): string {
  if (log.trigger_type === 'TEST') return 'Email Tes';
  if (log.is_zero_activity) return 'Tanpa aktivitas';
  if (log.pdf_bytes > 0) return `PDF (${Math.max(1, Math.round(log.pdf_bytes / 1024))} KB)`;
  return '—';
}

function triggerLabel(trigger: EmailReportLogItem['trigger_type']): string {
  switch (trigger) {
    case 'SCHEDULED':
      return 'Otomatis';
    case 'MANUAL':
      return 'Manual';
    case 'TEST':
      return 'Tes';
    default:
      return trigger;
  }
}

function logStatusBadge(status: EmailReportLogItem['status']) {
  switch (status) {
    case 'SENT':
      return (
        <span className="inline-flex items-center gap-1 rounded-full bg-emerald-100 px-2.5 py-0.5 text-[11px] font-bold text-emerald-700">
          <CheckCircle2 className="h-3 w-3" />
          <span>Terkirim</span>
        </span>
      );
    case 'PENDING':
      return (
        <span className="inline-flex items-center gap-1 rounded-full bg-amber-100 px-2.5 py-0.5 text-[11px] font-bold text-amber-800">
          <Clock className="h-3 w-3" />
          <span>Menunggu</span>
        </span>
      );
    case 'FAILED':
    default:
      return (
        <span className="inline-flex items-center gap-1 rounded-full bg-rose-100 px-2.5 py-0.5 text-[11px] font-bold text-rose-700">
          <XCircle className="h-3 w-3" />
          <span>Gagal</span>
        </span>
      );
  }
}

export function AdminEmailReportSection({
  onError,
  onNotice,
}: AdminEmailReportSectionProps) {
  const sendTimeInputId = useId();
  const recipientInputId = useId();
  const recipientErrId = useId();

  const [settings, setSettings] = useState<EmailReportSettingsResponse | null>(null);
  const [logs, setLogs] = useState<EmailReportLogItem[]>([]);
  const [logsTotal, setLogsTotal] = useState(0);
  const [logsTotalPages, setLogsTotalPages] = useState(1);
  const [logsPage, setLogsPage] = useState(1);
  const [logsStatus, setLogsStatus] = useState('');
  const [logsTrigger, setLogsTrigger] = useState('');
  const [logsQuery, setLogsQuery] = useState('');
  const [loadingLogs, setLoadingLogs] = useState(false);
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [testing, setTesting] = useState(false);

  const [enabled, setEnabled] = useState(false);
  const [sendTimeWib, setSendTimeWib] = useState('23:30');
  const [recipients, setRecipients] = useState<string[]>([]);
  const [newRecipient, setNewRecipient] = useState('');
  const [localRecipientError, setLocalRecipientError] = useState<string | null>(null);

  const loadData = useCallback(async () => {
    try {
      setLoading(true);
      const cfg = await api.adminGetEmailReportSettings();
      setSettings(cfg);
      setEnabled(cfg.enabled);
      setSendTimeWib(cfg.send_time_wib || '23:30');
      setRecipients(cfg.recipients);
      setLocalRecipientError(null);
    } catch (err) {
      onError(err instanceof Error ? err.message : 'Gagal memuat pengaturan laporan email');
    } finally {
      setLoading(false);
    }
  }, [onError]);

  const loadLogs = useCallback(
    async (signal?: AbortSignal) => {
      try {
        setLoadingLogs(true);
        const res = await api.adminListEmailReportLogs(
          {
            status: logsStatus || undefined,
            triggerType: logsTrigger || undefined,
            q: logsQuery || undefined,
            page: logsPage,
            limit: 20,
          },
          signal
        );
        setLogs(res.items);
        setLogsTotal(res.total);
        setLogsTotalPages(res.total_pages);
      } catch (err) {
        if (err instanceof DOMException && err.name === 'AbortError') return;
        onError(err instanceof Error ? err.message : 'Gagal memuat riwayat email');
      } finally {
        if (!signal?.aborted) setLoadingLogs(false);
      }
    },
    [logsStatus, logsTrigger, logsQuery, logsPage, onError]
  );

  useEffect(() => {
    void loadData();
  }, [loadData]);

  useEffect(() => {
    const ctrl = new AbortController();
    const timer = window.setTimeout(() => {
      void loadLogs(ctrl.signal);
    }, logsQuery ? 250 : 0);
    return () => {
      window.clearTimeout(timer);
      ctrl.abort();
    };
  }, [loadLogs, logsQuery]);

  const isDirty = useMemo(() => {
    if (!settings) return false;
    return (
      enabled !== settings.enabled ||
      sendTimeWib !== settings.send_time_wib ||
      JSON.stringify(recipients) !== JSON.stringify(settings.recipients)
    );
  }, [settings, enabled, sendTimeWib, recipients]);

  const handleAddRecipient = () => {
    const cleaned = newRecipient.trim().toLowerCase();
    setLocalRecipientError(null);
    if (!cleaned) return;
    if (cleaned.length > 254 || !BASIC_EMAIL_REGEX.test(cleaned) || cleaned.includes('..')) {
      setLocalRecipientError('Format alamat email tidak valid (contoh: pemilik@gmail.com).');
      return;
    }
    if (recipients.includes(cleaned)) {
      setLocalRecipientError('Alamat email tersebut sudah ada di daftar.');
      return;
    }
    if (recipients.length >= MAX_RECIPIENTS) {
      setLocalRecipientError(`Maksimal ${MAX_RECIPIENTS} alamat email penerima.`);
      return;
    }
    setRecipients((prev) => [...prev, cleaned]);
    setNewRecipient('');
  };

  const handleRemoveRecipient = (email: string) => {
    setRecipients((prev) => prev.filter((item) => item !== email));
    setLocalRecipientError(null);
  };

  const handleSave = async (e: React.FormEvent) => {
    e.preventDefault();
    onError(null);
    onNotice(null);
    setLocalRecipientError(null);

    if (newRecipient.trim() !== '') {
      setLocalRecipientError(
        'Klik tombol Tambah (+) terlebih dahulu atau kosongkan kolom email baru sebelum menyimpan.'
      );
      return;
    }

    if (enabled && recipients.length === 0) {
      onError('Tambahkan minimal 1 alamat email penerima saat laporan otomatis diaktifkan.');
      return;
    }

    try {
      setSaving(true);
      const updated = await api.adminUpdateEmailReportSettings({
        enabled,
        send_time_wib: sendTimeWib,
        recipients,
      });
      setSettings(updated);
      setEnabled(updated.enabled);
      setSendTimeWib(updated.send_time_wib);
      setRecipients(updated.recipients);
      const nextMsg = updated.next_scheduled_run_wib
        ? ` Jadwal kirim berikutnya: ${updated.next_scheduled_run_wib}.`
        : '';
      onNotice(`Pengaturan laporan email harian berhasil disimpan.${nextMsg}`);
      void loadLogs();
    } catch (err) {
      onError(err instanceof Error ? err.message : 'Gagal menyimpan pengaturan laporan email');
    } finally {
      setSaving(false);
    }
  };

  const handleSendTest = async () => {
    onError(null);
    onNotice(null);
    try {
      setTesting(true);
      const res = await api.adminSendTestEmail();
      onNotice(res.message);
      await Promise.all([loadData(), loadLogs()]);
    } catch (err) {
      onError(err instanceof Error ? err.message : 'Gagal mengirim email tes');
      void loadLogs();
    } finally {
      setTesting(false);
    }
  };

  if (loading && !settings) {
    return (
      <div className="rounded-2xl border border-brand-amber-soft bg-white p-8 text-center text-sm text-brand-brown/75">
        Memuat pengaturan laporan email...
      </div>
    );
  }

  const smtp = settings?.smtp;
  const savedHasRecipients = (settings?.recipients.length ?? 0) > 0;
  const canSendTest = Boolean(smtp?.configured && savedHasRecipients && !isDirty && !saving && !testing);

  return (
    <div className="space-y-4">
      {/* 1. SMTP Env Readiness Card */}
      <div className="rounded-2xl border border-brand-amber-soft bg-white p-4 shadow-sm sm:p-5">
        <div className="flex flex-wrap items-start justify-between gap-3">
          <div className="flex items-start gap-2.5">
            <div className="mt-0.5 rounded-xl bg-brand-cream p-2 text-brand-brown">
              <Server className="h-4 w-4" />
            </div>
            <div>
              <h3 className="text-sm font-extrabold text-brand-brown">
                Status Koneksi SMTP Server (.env)
              </h3>
              <p className="mt-0.5 text-xs text-brand-brown/75">
                {smtp?.message ?? 'Status SMTP belum diketahui.'}
              </p>
            </div>
          </div>

          <span
            className={`inline-flex items-center gap-1 rounded-full border px-2.5 py-1 text-[11px] font-extrabold ${
              smtp?.configured
                ? 'border-emerald-200 bg-emerald-50 text-emerald-700'
                : smtp?.status === 'INVALID'
                  ? 'border-rose-200 bg-rose-50 text-rose-700'
                  : 'border-amber-200 bg-amber-50 text-amber-800'
            }`}
          >
            {smtp?.configured ? (
              <>
                <CheckCircle2 className="h-3.5 w-3.5" />
                <span>Siap Mengirim</span>
              </>
            ) : (
              <>
                <AlertTriangle className="h-3.5 w-3.5" />
                <span>{smtp?.status === 'INVALID' ? 'Perlu Perbaikan' : 'Belum Diatur'}</span>
              </>
            )}
          </span>
        </div>

        {smtp?.configured ? (
          <div className="mt-3 grid gap-2 rounded-xl border border-brand-amber-soft/70 bg-brand-cream/40 px-3.5 py-2.5 text-xs sm:grid-cols-3">
            <div>
              <span className="text-[11px] font-semibold text-brand-brown/65">Server &amp; Port</span>
              <p className="font-mono font-bold text-brand-brown">
                {smtp.host}:{smtp.port}
              </p>
            </div>
            <div>
              <span className="text-[11px] font-semibold text-brand-brown/65">Enkripsi</span>
              <p className="font-bold text-brand-brown">
                {smtp.tls_mode === 'implicit' ? 'Implicit TLS (465)' : 'STARTTLS (587)'}
              </p>
            </div>
            <div>
              <span className="text-[11px] font-semibold text-brand-brown/65">Alamat Pengirim</span>
              <p className="truncate font-semibold tabular-nums text-brand-brown" title={smtp.from_address ?? ''}>
                {smtp.from_address}
              </p>
            </div>
          </div>
        ) : (
          <div className="mt-3 rounded-xl border border-amber-200 bg-amber-50/70 p-3 text-xs text-brand-brown/85">
            <p className="font-bold text-brand-brown">
              Demi keamanan, sandi SMTP / Gmail App Password hanya disimpan di file environment server (bukan di database):
            </p>
            <pre className="mt-2 overflow-x-auto rounded-lg border border-amber-200/80 bg-white px-3 py-2 font-mono text-[11px] text-slate-800">
{`SMTP_HOST=smtp.gmail.com
SMTP_PORT=587
SMTP_TLS_MODE=starttls
SMTP_USERNAME=emailanda@gmail.com
SMTP_PASSWORD=app-password-16-digit
SMTP_FROM=emailanda@gmail.com`}
            </pre>
            <p className="mt-1.5 text-[11px] text-brand-brown/70">
              Tambahkan ke <code className="font-mono">/etc/nota-digital.env</code> lalu restart layanan server.
            </p>
          </div>
        )}
      </div>

      {/* 2. Schedule & Recipients Form */}
      <form
        onSubmit={handleSave}
        className="space-y-4 rounded-2xl border border-brand-amber-soft bg-white p-4 shadow-sm sm:p-5"
      >
        <div className="flex flex-wrap items-start justify-between gap-3">
          <div>
            <h3 className="text-sm font-extrabold text-brand-brown">
              Jadwal Otomatis &amp; Daftar Penerima Laporan PDF
            </h3>
            <p className="mt-0.5 text-xs text-brand-brown/70">
              Laporan lengkap dan analisa harian otomatis dikirim setiap hari sesuai jam WIB, terlepas dari status toko buka atau tutup.
            </p>
          </div>

          <label className="inline-flex shrink-0 cursor-pointer items-center gap-2 rounded-xl border border-brand-amber-soft bg-brand-cream/60 px-3 py-2 text-xs font-extrabold text-brand-brown focus-within:ring-2 focus-within:ring-brand-orange">
            <input
              type="checkbox"
              checked={enabled}
              onChange={(e) => setEnabled(e.target.checked)}
              className="h-4 w-4 accent-brand-orange focus:outline-none"
            />
            <span>{enabled ? 'Otomatis Aktif' : 'Otomatis Nonaktif'}</span>
          </label>
        </div>

        <div className="grid gap-4 sm:grid-cols-2">
          <div>
            <label
              htmlFor={sendTimeInputId}
              className="mb-1 block text-xs font-bold text-brand-brown"
            >
              Jam Kirim Harian (WIB)
            </label>
            <div className="flex items-center gap-2">
              <input
                id={sendTimeInputId}
                type="time"
                required
                value={sendTimeWib}
                onChange={(e) => setSendTimeWib(e.target.value)}
                className="h-11 rounded-xl border border-brand-amber-soft bg-white px-3.5 text-sm font-bold tabular-nums text-brand-brown focus:border-brand-orange focus:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange"
              />
              <span className="rounded-lg border border-brand-amber-soft bg-brand-cream px-2.5 py-1.5 text-xs font-bold text-brand-brown">
                WIB (+07:00)
              </span>
            </div>
            <p className="mt-1 text-[11px] text-brand-brown/65">
              Default jam 23:30 WIB. Jika diaktifkan setelah jam kirim hari ini lewat, jadwal otomatis dimulai besok.
            </p>
          </div>

          <div className="rounded-xl border border-brand-amber-soft/80 bg-brand-cream/40 px-3.5 py-3">
            <p className="text-[11px] font-bold uppercase tracking-wide text-brand-brown/65">
              Jadwal Kirim Berikutnya
            </p>
            <p className="mt-1 text-sm font-extrabold text-brand-brown">
              {!enabled
                ? 'Tidak terjadwal (otomatis nonaktif)'
                : isDirty
                  ? 'Simpan perubahan untuk memperbarui jadwal'
                  : settings?.next_scheduled_run_wib ?? 'Tambahkan minimal 1 penerima'}
            </p>
            <p className="mt-1 text-[11px] text-brand-brown/70">
              Pada hari libur / tanpa aktivitas, sistem mengirim ringkasan singkat tanpa lampiran PDF.
            </p>
          </div>
        </div>

        {/* Recipients */}
        <div className="space-y-2.5 border-t border-brand-amber-soft/70 pt-3">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <label
              htmlFor={recipientInputId}
              className="text-xs font-bold text-brand-brown"
            >
              Email Penerima ({recipients.length}/{MAX_RECIPIENTS})
            </label>
            <span className="text-[11px] text-brand-brown/60">
              Bisa lebih dari 1 penerima (Pemilik, Akuntan, Manajer)
            </span>
          </div>

          <div className="flex flex-wrap gap-2">
            <input
              id={recipientInputId}
              type="email"
              value={newRecipient}
              aria-invalid={localRecipientError ? true : undefined}
              aria-describedby={localRecipientError ? recipientErrId : undefined}
              onChange={(e) => {
                setNewRecipient(e.target.value);
                if (localRecipientError) setLocalRecipientError(null);
              }}
              onKeyDown={(e) => {
                if (e.key === 'Enter') {
                  e.preventDefault();
                  handleAddRecipient();
                }
              }}
              placeholder="contoh: pemilik@gmail.com"
              className="h-10 min-w-[220px] flex-1 rounded-xl border border-brand-amber-soft bg-white px-3 text-sm text-brand-brown focus:border-brand-orange focus:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange"
            />
            <button
              type="button"
              onClick={handleAddRecipient}
              disabled={recipients.length >= MAX_RECIPIENTS || newRecipient.trim() === ''}
              className="inline-flex h-10 items-center gap-1.5 rounded-xl border border-brand-amber bg-brand-cream px-3.5 text-xs font-bold text-brand-brown hover:bg-brand-cream-deep focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange disabled:cursor-not-allowed disabled:opacity-50"
            >
              <Plus className="h-4 w-4" />
              <span>Tambah</span>
            </button>
          </div>

          {localRecipientError && (
            <p id={recipientErrId} role="alert" className="text-xs font-semibold text-rose-700">
              {localRecipientError}
            </p>
          )}

          {recipients.length === 0 ? (
            <div className="rounded-xl border border-dashed border-brand-amber-soft bg-brand-cream/30 px-3.5 py-3 text-xs text-brand-brown/70">
              Belum ada alamat email penerima yang ditambahkan.
            </div>
          ) : (
            <div className="grid gap-2 sm:grid-cols-2">
              {recipients.map((email, idx) => (
                <div
                  key={email}
                  className="flex items-center justify-between gap-2 rounded-xl border border-brand-amber-soft bg-brand-cream/40 px-3 py-2"
                >
                  <div className="flex min-w-0 items-center gap-2">
                    <Mail className="h-3.5 w-3.5 shrink-0 text-brand-brown/65" />
                    <span className="truncate text-xs font-semibold text-brand-brown">
                      {idx + 1}. {email}
                    </span>
                  </div>
                  <button
                    type="button"
                    aria-label={`Hapus ${email}`}
                    title={`Hapus ${email}`}
                    onClick={() => handleRemoveRecipient(email)}
                    className="inline-flex h-9 w-9 shrink-0 items-center justify-center rounded-lg text-rose-600 transition hover:bg-rose-100 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-rose-500"
                  >
                    <Trash2 className="h-4 w-4" />
                  </button>
                </div>
              ))}
            </div>
          )}
        </div>

        <div className="flex flex-wrap items-center justify-between gap-3 border-t border-brand-amber-soft/70 pt-3">
          <span className="text-[11px] text-brand-brown/65">
            {settings?.updated_at
              ? `Terakhir diubah ${formatDateTimeSeconds(settings.updated_at)} oleh @${settings.updated_by_username || 'system'}`
              : 'Pengaturan default (nonaktif, 23:30 WIB)'}
          </span>

          <div className="flex flex-wrap items-center gap-2">
            <button
              type="button"
              onClick={() => void handleSendTest()}
              disabled={!canSendTest}
              title={
                !smtp?.configured
                  ? 'SMTP server belum dikonfigurasi di .env'
                  : isDirty
                    ? 'Simpan perubahan terlebih dahulu sebelum mengirim tes'
                    : !savedHasRecipients
                      ? 'Simpan minimal 1 penerima terlebih dahulu'
                      : 'Kirim email tes ke penerima tersimpan'
              }
              className="inline-flex h-11 items-center gap-2 rounded-xl border border-brand-amber bg-white px-4 text-xs font-extrabold text-brand-brown shadow-sm hover:bg-brand-cream focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange disabled:cursor-not-allowed disabled:opacity-50 sm:text-sm"
            >
              <Send className="h-4 w-4" />
              <span>{testing ? 'Mengirim Tes...' : 'Kirim Tes'}</span>
            </button>
            <button
              type="submit"
              disabled={saving}
              className="inline-flex h-11 items-center gap-2 rounded-xl bg-brand-orange px-4 text-xs font-extrabold text-white shadow-sm hover:bg-brand-orange-dark focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange disabled:opacity-60 sm:text-sm"
            >
              <Save className="h-4 w-4" />
              <span>{saving ? 'Menyimpan...' : 'Simpan Pengaturan'}</span>
            </button>
          </div>
        </div>

        {isDirty && (
          <p className="text-[11px] font-semibold text-amber-800">
            Ada perubahan yang belum disimpan — klik Simpan Pengaturan sebelum mengirim email tes.
          </p>
        )}
      </form>

      {/* 3. Recent Email Delivery Logs */}
      <div className="overflow-hidden rounded-2xl border border-brand-amber-soft bg-white shadow-sm">
        <div className="flex flex-wrap items-center justify-between gap-2 border-b border-brand-amber-soft/70 px-4 py-3.5 sm:px-5">
          <div className="flex items-center gap-2">
            <FileText className="h-4 w-4 text-brand-brown" />
            <h3 className="text-sm font-extrabold text-brand-brown">
              Riwayat Pengiriman Email (<span className="tabular-nums">{logsTotal}</span>)
            </h3>
          </div>
          <button
            type="button"
            onClick={() => void loadLogs()}
            disabled={loadingLogs}
            className="inline-flex h-9 items-center gap-1.5 rounded-xl border border-brand-amber-soft bg-white px-3 text-xs font-bold text-brand-brown hover:bg-brand-cream focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange disabled:opacity-50"
          >
            <RefreshCw className={`h-3.5 w-3.5 ${loadingLogs ? 'animate-spin' : ''}`} />
            <span>Muat Ulang</span>
          </button>
        </div>

        <div className="flex flex-wrap items-center gap-2 border-b border-brand-amber-soft/60 bg-brand-cream/40 px-4 py-2.5 sm:px-5">
          <div className="relative min-w-[200px] flex-1">
            <Search className="pointer-events-none absolute left-3 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-brand-brown/50" />
            <input
              type="text"
              aria-label="Cari riwayat pengiriman email"
              value={logsQuery}
              onChange={(e) => {
                setLogsQuery(e.target.value);
                setLogsPage(1);
              }}
              placeholder="Cari tanggal, penerima, subjek, atau error..."
              className="h-10 w-full rounded-xl border border-brand-amber-soft bg-white pl-9 pr-8 text-xs text-brand-brown placeholder:text-brand-brown/50 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange"
            />
            {logsQuery && (
              <button
                type="button"
                aria-label="Hapus pencarian riwayat email"
                onClick={() => {
                  setLogsQuery('');
                  setLogsPage(1);
                }}
                className="absolute right-2 top-1/2 -translate-y-1/2 rounded-md p-1 text-brand-brown/50 hover:bg-brand-cream hover:text-brand-brown"
              >
                <X className="h-3.5 w-3.5" />
              </button>
            )}
          </div>
          <select
            aria-label="Filter status email"
            value={logsStatus}
            onChange={(e) => {
              setLogsStatus(e.target.value);
              setLogsPage(1);
            }}
            className="h-10 rounded-xl border border-brand-amber-soft bg-white px-3 text-xs font-semibold text-brand-brown focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange"
          >
            <option value="">Semua Status</option>
            <option value="SENT">Terkirim</option>
            <option value="FAILED">Gagal</option>
            <option value="PENDING">Pending</option>
          </select>
          <select
            aria-label="Filter jenis pemicu email"
            value={logsTrigger}
            onChange={(e) => {
              setLogsTrigger(e.target.value);
              setLogsPage(1);
            }}
            className="h-10 rounded-xl border border-brand-amber-soft bg-white px-3 text-xs font-semibold text-brand-brown focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange"
          >
            <option value="">Semua Jenis</option>
            <option value="SCHEDULED">Otomatis</option>
            <option value="MANUAL">Manual</option>
            <option value="TEST">Tes</option>
          </select>
        </div>

        {logs.length === 0 ? (
          <div className="px-4 py-8 text-center text-xs text-brand-brown/75">
            {logsQuery || logsStatus || logsTrigger ? (
              <div className="flex flex-col items-center gap-2">
                <span>Tidak ada riwayat email yang cocok dengan filter saat ini.</span>
                <button
                  type="button"
                  onClick={() => {
                    setLogsQuery('');
                    setLogsStatus('');
                    setLogsTrigger('');
                    setLogsPage(1);
                  }}
                  className="inline-flex h-8 items-center rounded-lg border border-brand-amber-soft bg-white px-3 text-xs font-bold text-brand-brown hover:bg-brand-cream"
                >
                  Reset Filter
                </button>
              </div>
            ) : (
              'Belum ada riwayat pengiriman email laporan.'
            )}
          </div>
        ) : (
          <div className={`overflow-x-auto px-4 py-2 transition-opacity duration-150 sm:px-5 ${loadingLogs ? 'opacity-60' : ''}`}>
            <table className="w-full min-w-[680px] text-left text-xs">
              <thead>
                <tr className="border-b border-brand-amber-soft/80 text-[11px] font-extrabold uppercase tracking-wide text-brand-brown/65">
                  <th className="py-2 pr-3">Waktu</th>
                  <th className="py-2 pr-3">Tanggal Laporan</th>
                  <th className="py-2 pr-3">Jenis</th>
                  <th className="py-2 pr-3">Status</th>
                  <th className="py-2 pr-3">Lampiran</th>
                  <th className="py-2 pr-3">Penerima</th>
                  <th className="py-2">Keterangan</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-brand-amber-soft/50">
                {logs.map((log) => (
                  <tr key={log.id} className="align-top hover:bg-brand-cream/25">
                    <td className="py-2.5 pr-3 whitespace-nowrap text-[11px] tabular-nums text-brand-brown">
                      {formatDateTimeSeconds(log.completed_at ?? log.started_at)}
                    </td>
                    <td className="py-2.5 pr-3 whitespace-nowrap font-bold tabular-nums text-brand-brown">
                      {log.trigger_type === 'TEST' ? '—' : formatYmdToDmy(log.business_date)}
                    </td>
                    <td className="py-2.5 pr-3 whitespace-nowrap">
                      <span className="rounded-md bg-brand-cream px-2 py-0.5 text-[11px] font-bold text-brand-brown">
                        {triggerLabel(log.trigger_type)}
                      </span>
                      {log.triggered_by_username && (
                        <span className="ml-1 text-[11px] text-brand-brown/60">
                          @{log.triggered_by_username}
                        </span>
                      )}
                    </td>
                    <td className="py-2.5 pr-3 whitespace-nowrap">{logStatusBadge(log.status)}</td>
                    <td className="py-2.5 pr-3 whitespace-nowrap font-semibold text-brand-brown/80">
                      {formatAttachmentMeta(log)}
                    </td>
                    <td className="py-2.5 pr-3">
                      <span className="font-semibold text-brand-brown">
                        {log.recipient_count} email
                      </span>
                      {log.recipients.length > 0 && (
                        <p
                          className="max-w-[180px] truncate text-[11px] text-brand-brown/65"
                          title={log.recipients.join(', ')}
                        >
                          {log.recipients.join(', ')}
                        </p>
                      )}
                    </td>
                    <td className="py-2.5 text-[11px] text-brand-brown/80">
                      {log.status === 'FAILED' && log.error_message ? (
                        <span className="font-semibold text-rose-700">{log.error_message}</span>
                      ) : (
                        <span className="line-clamp-2" title={log.subject}>
                          {log.subject || '—'}
                        </span>
                      )}
                      {log.attempt_count > 1 && (
                        <span className="ml-1 text-brand-brown/60">
                          (percobaan #{log.attempt_count})
                        </span>
                      )}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
        <PaginationBar
          page={logsPage}
          totalPages={logsTotalPages}
          total={logsTotal}
          limit={20}
          loading={loadingLogs}
          onPageChange={setLogsPage}
        />
      </div>
    </div>
  );
}
