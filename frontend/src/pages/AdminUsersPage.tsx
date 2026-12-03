import { useCallback, useEffect, useId, useMemo, useState } from 'react';
import {
  AlertCircle,
  Banknote,
  CheckCircle2,
  Clock,
  Edit3,
  History,
  KeyRound,
  Lock,
  Mail,
  Plus,
  Receipt,
  RefreshCw,
  Save,
  Search,
  Shield,
  ShieldAlert,
  Unlock,
  Users,
  X,
} from 'lucide-react';
import { api } from '../api/client';
import { AdminEmailReportSection } from '../components/AdminEmailReportSection';
import { BottomSheet } from '../components/BottomSheet';
import { PaginationBar } from '../components/PaginationBar';
import {
  STORE_NAME,
  type AdminUser,
  type AuthEventLog,
  type AuthRetentionPolicy,
  type AuthUser,
  type ReceiptHeaderFontSize,
  type ReceiptSettings,
  type UserRole,
  type UserSessionLog,
} from '../types';
import {
  formatDateTimeSeconds,
  formatThousandsInput,
  parseThousandsInput,
} from '../utils/format';

interface AdminUsersPageProps {
  currentUser: AuthUser;
  receiptSettings: ReceiptSettings | null;
  onReceiptSettingsUpdated: (settings: ReceiptSettings) => void;
}

type AdminSection = 'users' | 'sessions' | 'events' | 'receipt' | 'payment' | 'email';

const ROLE_OPTIONS: Array<{ value: UserRole; label: string; desc: string }> = [
  { value: 'waiter', label: 'Pelayan', desc: 'Hanya akses Catat Nota' },
  { value: 'cashier', label: 'Kasir', desc: 'Akses Catat Nota + Kasir & Nota' },
  { value: 'owner', label: 'Pemilik', desc: 'Semua fitur operasional (tanpa menu Admin)' },
  { value: 'admin', label: 'Administrator', desc: 'Akses penuh termasuk Kelola Pengguna & Log' },
];

export function roleBadge(role: UserRole): { label: string; cls: string } {
  switch (role) {
    case 'admin':
      return { label: 'Admin', cls: 'bg-purple-100 text-purple-800 border-purple-200' };
    case 'owner':
      return { label: 'Pemilik', cls: 'bg-emerald-100 text-emerald-800 border-emerald-200' };
    case 'cashier':
      return { label: 'Kasir', cls: 'bg-sky-100 text-sky-800 border-sky-200' };
    case 'waiter':
      return { label: 'Pelayan', cls: 'bg-amber-100 text-amber-800 border-amber-200' };
  }
}

export function AdminUsersPage({
  currentUser,
  receiptSettings,
  onReceiptSettingsUpdated,
}: AdminUsersPageProps) {
  const [section, setSection] = useState<AdminSection>('users');
  const [users, setUsers] = useState<AdminUser[]>([]);
  const [sessions, setSessions] = useState<UserSessionLog[]>([]);
  const [sessionsTotal, setSessionsTotal] = useState(0);
  const [sessionsTotalPages, setSessionsTotalPages] = useState(1);
  const [sessionsPage, setSessionsPage] = useState(1);
  const [sessionsStatus, setSessionsStatus] = useState('');
  const [sessionsQuery, setSessionsQuery] = useState('');
  const [loadingSessions, setLoadingSessions] = useState(false);

  const [events, setEvents] = useState<AuthEventLog[]>([]);
  const [eventsTotal, setEventsTotal] = useState(0);
  const [eventsTotalPages, setEventsTotalPages] = useState(1);
  const [eventsPage, setEventsPage] = useState(1);
  const [eventsType, setEventsType] = useState('');
  const [eventsQuery, setEventsQuery] = useState('');
  const [loadingEvents, setLoadingEvents] = useState(false);

  const [activeSessionCount, setActiveSessionCount] = useState(0);
  const [retentionPolicy, setRetentionPolicy] = useState<AuthRetentionPolicy | null>(null);
  const [filterUserId, setFilterUserId] = useState<string>('');
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [appVersion, setAppVersion] = useState<string | null>(null);

  // Receipt header/footer settings
  const [receiptHeader, setReceiptHeader] = useState(
    receiptSettings?.header_text ?? STORE_NAME
  );
  const [receiptFooter, setReceiptFooter] = useState(
    receiptSettings?.footer_text ?? 'Terima kasih atas kunjungan Anda!'
  );
  const [receiptHeaderBold, setReceiptHeaderBold] = useState(
    receiptSettings?.header_bold ?? true
  );
  const [receiptHeaderFontSize, setReceiptHeaderFontSize] = useState<ReceiptHeaderFontSize>(
    receiptSettings?.header_font_size ?? 'tall'
  );
  const [receiptReviewEnabled, setReceiptReviewEnabled] = useState(
    receiptSettings?.review_enabled ?? false
  );
  const [receiptReviewText, setReceiptReviewText] = useState(
    receiptSettings?.review_text ?? ''
  );
  const [receiptReviewUrl, setReceiptReviewUrl] = useState(
    receiptSettings?.review_url ?? ''
  );
  const [receiptUpdatedMeta, setReceiptUpdatedMeta] = useState<{
    at: string;
    by: string;
  } | null>(
    receiptSettings?.updated_at
      ? { at: receiptSettings.updated_at, by: receiptSettings.updated_by_username }
      : null
  );
  const [savingReceipt, setSavingReceipt] = useState(false);

  // Minimum payment settings
  const minCashInputId = useId();
  const minQrisInputId = useId();
  const [minCashInput, setMinCashInput] = useState('1');
  const [minQrisInput, setMinQrisInput] = useState('1');
  const [paymentUpdatedMeta, setPaymentUpdatedMeta] = useState<{
    at: string;
    by: string;
  } | null>(null);
  const [savingPayment, setSavingPayment] = useState(false);

  // Create user modal
  const [createOpen, setCreateOpen] = useState(false);
  const [newUsername, setNewUsername] = useState('');
  const [newFullName, setNewFullName] = useState('');
  const [newRole, setNewRole] = useState<UserRole>('waiter');
  const [newPassword, setNewPassword] = useState('');
  const [saving, setSaving] = useState(false);

  // Edit user modal
  const [editTarget, setEditTarget] = useState<AdminUser | null>(null);
  const [editFullName, setEditFullName] = useState('');
  const [editRole, setEditRole] = useState<UserRole>('waiter');
  const [editActive, setEditActive] = useState(true);

  // Reset password modal
  const [resetTarget, setResetTarget] = useState<AdminUser | null>(null);
  const [resetPasswordVal, setResetPasswordVal] = useState('');

  const loadAll = useCallback(async () => {
    try {
      setLoading(true);
      setError(null);
      const [uList, activeSessRes, retPolicy, rCfg, pCfg, hInfo] = await Promise.all([
        api.adminListUsers(),
        api.adminListSessions({ status: 'ACTIVE', page: 1, limit: 1 }).catch(() => null),
        api.adminGetAuthRetention().catch(() => null),
        api.getReceiptSettings(),
        api.getPaymentSettings(),
        api.health().catch(() => null),
      ]);
      setUsers(uList);
      setActiveSessionCount(activeSessRes?.total ?? 0);
      setRetentionPolicy(retPolicy);
      if (hInfo?.version) {
        const sha = hInfo.git_sha && hInfo.git_sha !== 'unknown' ? ` (${hInfo.git_sha})` : '';
        setAppVersion(`v${hInfo.version}${sha}`);
      }
      setReceiptHeader(rCfg.header_text);
      setReceiptFooter(rCfg.footer_text);
      setReceiptHeaderBold(rCfg.header_bold);
      setReceiptHeaderFontSize(rCfg.header_font_size);
      setReceiptReviewEnabled(rCfg.review_enabled);
      setReceiptReviewText(rCfg.review_text);
      setReceiptReviewUrl(rCfg.review_url);
      setReceiptUpdatedMeta(
        rCfg.updated_at ? { at: rCfg.updated_at, by: rCfg.updated_by_username } : null
      );
      onReceiptSettingsUpdated(rCfg);
      setMinCashInput(formatThousandsInput(String(pCfg.min_cash_payment || 1)));
      setMinQrisInput(formatThousandsInput(String(pCfg.min_qris_payment || 1)));
      setPaymentUpdatedMeta(
        pCfg.updated_at ? { at: pCfg.updated_at, by: pCfg.updated_by_username } : null
      );
    } catch (err) {
      setError(err instanceof Error ? err.message : 'Gagal memuat data pengguna');
    } finally {
      setLoading(false);
    }
  }, [onReceiptSettingsUpdated]);

  useEffect(() => {
    void loadAll();
  }, [loadAll]);

  useEffect(() => {
    if (section !== 'sessions') return;
    const ctrl = new AbortController();
    const timer = window.setTimeout(async () => {
      try {
        setLoadingSessions(true);
        const res = await api.adminListSessions(
          {
            userId: filterUserId ? Number(filterUserId) : undefined,
            status: sessionsStatus || undefined,
            q: sessionsQuery || undefined,
            page: sessionsPage,
            limit: 20,
          },
          ctrl.signal
        );
        setSessions(res.items);
        setSessionsTotal(res.total);
        setSessionsTotalPages(res.total_pages);
      } catch (err) {
        if (err instanceof DOMException && err.name === 'AbortError') return;
        setError(err instanceof Error ? err.message : 'Gagal memuat riwayat sesi');
      } finally {
        if (!ctrl.signal.aborted) setLoadingSessions(false);
      }
    }, sessionsQuery ? 250 : 0);

    return () => {
      window.clearTimeout(timer);
      ctrl.abort();
    };
  }, [section, filterUserId, sessionsStatus, sessionsQuery, sessionsPage]);

  useEffect(() => {
    if (section !== 'events') return;
    const ctrl = new AbortController();
    const timer = window.setTimeout(async () => {
      try {
        setLoadingEvents(true);
        const res = await api.adminListAuthEvents(
          {
            userId: filterUserId ? Number(filterUserId) : undefined,
            eventType: eventsType || undefined,
            q: eventsQuery || undefined,
            page: eventsPage,
            limit: 20,
          },
          ctrl.signal
        );
        setEvents(res.items);
        setEventsTotal(res.total);
        setEventsTotalPages(res.total_pages);
      } catch (err) {
        if (err instanceof DOMException && err.name === 'AbortError') return;
        setError(err instanceof Error ? err.message : 'Gagal memuat log keamanan');
      } finally {
        if (!ctrl.signal.aborted) setLoadingEvents(false);
      }
    }, eventsQuery ? 250 : 0);

    return () => {
      window.clearTimeout(timer);
      ctrl.abort();
    };
  }, [section, filterUserId, eventsType, eventsQuery, eventsPage]);

  const stats = useMemo(() => {
    const total = users.length;
    const active = users.filter((u) => u.is_active).length;
    const locked = users.filter((u) => u.is_locked).length;
    return { total, active, locked, activeSessions: activeSessionCount };
  }, [users, activeSessionCount]);

  const handleSaveReceiptSettings = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!receiptHeader.trim()) {
      setError('Header nota wajib diisi.');
      return;
    }
    if (receiptReviewEnabled && !receiptReviewUrl.trim()) {
      setError('Link URL ulasan wajib diisi saat Bagian Ulasan diaktifkan.');
      return;
    }
    try {
      setSavingReceipt(true);
      setError(null);
      setNotice(null);
      const updated = await api.adminUpdateReceiptSettings({
        header_text: receiptHeader,
        footer_text: receiptFooter,
        header_bold: receiptHeaderBold,
        header_font_size: receiptHeaderFontSize,
        review_enabled: receiptReviewEnabled,
        review_text: receiptReviewText,
        review_url: receiptReviewUrl,
      });
      setReceiptHeader(updated.header_text);
      setReceiptFooter(updated.footer_text);
      setReceiptHeaderBold(updated.header_bold);
      setReceiptHeaderFontSize(updated.header_font_size);
      setReceiptReviewEnabled(updated.review_enabled);
      setReceiptReviewText(updated.review_text);
      setReceiptReviewUrl(updated.review_url);
      setReceiptUpdatedMeta({ at: updated.updated_at, by: updated.updated_by_username });
      onReceiptSettingsUpdated(updated);
      setNotice('Pengaturan struk nota berhasil disimpan dan langsung aktif.');
    } catch (err) {
      setError(err instanceof Error ? err.message : 'Gagal menyimpan pengaturan nota');
    } finally {
      setSavingReceipt(false);
    }
  };

  const handleSavePaymentSettings = async (e: React.FormEvent) => {
    e.preventDefault();
    const cashVal = minCashInput.trim() === '' ? null : parseThousandsInput(minCashInput);
    const qrisVal = minQrisInput.trim() === '' ? null : parseThousandsInput(minQrisInput);
    if (cashVal !== null && (!Number.isFinite(cashVal) || cashVal < 1)) {
      setError('Minimal bayar Tunai minimal Rp 1 (atau kosongkan untuk otomatis Rp 1).');
      return;
    }
    if (qrisVal !== null && (!Number.isFinite(qrisVal) || qrisVal < 1)) {
      setError('Minimal bayar QRIS minimal Rp 1 (atau kosongkan untuk otomatis Rp 1).');
      return;
    }
    try {
      setSavingPayment(true);
      setError(null);
      setNotice(null);
      const updated = await api.adminUpdatePaymentSettings({
        min_cash_payment: cashVal,
        min_qris_payment: qrisVal,
      });
      setMinCashInput(formatThousandsInput(String(updated.min_cash_payment)));
      setMinQrisInput(formatThousandsInput(String(updated.min_qris_payment)));
      setPaymentUpdatedMeta({ at: updated.updated_at, by: updated.updated_by_username });
      setNotice('Pengaturan minimal pembayaran berhasil disimpan dan langsung aktif.');
    } catch (err) {
      setError(err instanceof Error ? err.message : 'Gagal menyimpan pengaturan minimal pembayaran');
    } finally {
      setSavingPayment(false);
    }
  };

  const handleCreateUser = async (e?: React.FormEvent) => {
    if (e) e.preventDefault();
    try {
      setSaving(true);
      setError(null);
      setNotice(null);
      await api.adminCreateUser({
        username: newUsername.trim(),
        full_name: newFullName.trim(),
        role: newRole,
        password: newPassword,
      });
      setCreateOpen(false);
      setNewUsername('');
      setNewFullName('');
      setNewRole('waiter');
      setNewPassword('');
      setNotice('Pengguna baru berhasil ditambahkan.');
      await loadAll();
    } catch (err) {
      setError(err instanceof Error ? err.message : 'Gagal membuat pengguna');
    } finally {
      setSaving(false);
    }
  };

  const openEditModal = (u: AdminUser) => {
    setEditTarget(u);
    setEditFullName(u.full_name);
    setEditRole(u.role);
    setEditActive(u.is_active);
    setError(null);
  };

  const handleUpdateUser = async (e?: React.FormEvent) => {
    if (e) e.preventDefault();
    if (!editTarget) return;
    try {
      setSaving(true);
      setError(null);
      setNotice(null);
      await api.adminUpdateUser(editTarget.id, {
        full_name: editFullName.trim(),
        role: editRole,
        is_active: editActive,
      });
      setEditTarget(null);
      setNotice(`Data pengguna '${editTarget.username}' berhasil diperbarui.`);
      await loadAll();
    } catch (err) {
      setError(err instanceof Error ? err.message : 'Gagal memperbarui pengguna');
    } finally {
      setSaving(false);
    }
  };

  const handleResetPassword = async (e?: React.FormEvent) => {
    if (e) e.preventDefault();
    if (!resetTarget) return;
    try {
      setSaving(true);
      setError(null);
      setNotice(null);
      await api.adminResetPassword(resetTarget.id, resetPasswordVal);
      setResetTarget(null);
      setResetPasswordVal('');
      setNotice(`Password pengguna '${resetTarget.username}' berhasil direset.`);
      await loadAll();
    } catch (err) {
      setError(err instanceof Error ? err.message : 'Gagal mereset password');
    } finally {
      setSaving(false);
    }
  };

  const handleUnlockUser = async (u: AdminUser) => {
    try {
      setError(null);
      setNotice(null);
      await api.adminUnlockUser(u.id);
      setNotice(`Kunci akun '${u.username}' berhasil dibuka.`);
      await loadAll();
    } catch (err) {
      setError(err instanceof Error ? err.message : 'Gagal membuka kunci akun');
    }
  };

  const sessionStatusBadge = (status: UserSessionLog['status']) => {
    switch (status) {
      case 'ACTIVE':
        return (
          <span className="inline-flex items-center rounded-full bg-emerald-100 px-2.5 py-0.5 text-[11px] font-bold text-emerald-700">
            Aktif
          </span>
        );
      case 'LOGGED_OUT':
        return (
          <span className="inline-flex items-center rounded-full bg-slate-100 px-2.5 py-0.5 text-[11px] font-bold text-slate-600">
            Logout
          </span>
        );
      case 'EXPIRED':
        return (
          <span className="inline-flex items-center rounded-full bg-amber-100 px-2.5 py-0.5 text-[11px] font-bold text-amber-700">
            Kedaluwarsa
          </span>
        );
    }
  };

  const eventBadge = (type: AuthEventLog['event_type']) => {
    switch (type) {
      case 'LOGIN_SUCCESS':
        return <span className="rounded-full bg-emerald-100 px-2 py-0.5 text-[11px] font-bold text-emerald-700">Login</span>;
      case 'LOGOUT':
        return <span className="rounded-full bg-slate-100 px-2 py-0.5 text-[11px] font-bold text-slate-700">Logout</span>;
      case 'LOGIN_FAILED':
        return <span className="rounded-full bg-rose-100 px-2 py-0.5 text-[11px] font-bold text-rose-700">Gagal Login</span>;
      case 'ACCOUNT_LOCKED':
        return <span className="rounded-full bg-amber-100 px-2 py-0.5 text-[11px] font-bold text-amber-800">Terkunci</span>;
      case 'ACCOUNT_UNLOCKED':
        return <span className="rounded-full bg-sky-100 px-2 py-0.5 text-[11px] font-bold text-sky-700">Dibuka</span>;
    }
  };

  return (
    <div className="space-y-4">
      {/* Header Bar */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <div className="flex flex-wrap items-center gap-2">
            <h2 className="text-lg font-extrabold text-slate-900">
              Kelola Pengguna &amp; Log Login
            </h2>
            {appVersion && (
              <span className="rounded-full border border-brand-amber-soft bg-brand-cream px-2 py-0.5 font-mono text-[11px] font-bold text-brand-brown/80">
                {appVersion}
              </span>
            )}
          </div>
          <p className="text-xs text-slate-500">
            Atur akun staf, buka kunci akun yang terkunci, dan pantau waktu login/logout.
          </p>
        </div>

        <div className="flex items-center gap-2">
          <button
            type="button"
            onClick={() => void loadAll()}
            disabled={loading}
            className="inline-flex h-10 items-center gap-1.5 rounded-xl border border-slate-200 bg-white px-3 text-xs font-bold text-slate-700 hover:bg-slate-50"
          >
            <RefreshCw className={`h-3.5 w-3.5 ${loading ? 'animate-spin' : ''}`} />
            <span>Muat Ulang</span>
          </button>
          <button
            type="button"
            onClick={() => {
              setError(null);
              setCreateOpen(true);
            }}
            className="inline-flex h-10 items-center gap-1.5 rounded-xl bg-brand-orange px-3.5 text-xs font-bold text-white shadow-sm hover:bg-brand-orange-dark"
          >
            <Plus className="h-4 w-4" />
            <span>Tambah Pengguna</span>
          </button>
        </div>
      </div>

      {/* KPI Summary */}
      <div className="grid grid-cols-2 gap-3 sm:grid-cols-4">
        <div className="rounded-2xl border border-slate-200 bg-white p-3.5">
          <p className="text-xs font-semibold text-slate-500">Total Pengguna</p>
          <p className="mt-1 text-2xl font-extrabold text-slate-900">{stats.total}</p>
        </div>
        <div className="rounded-2xl border border-slate-200 bg-white p-3.5">
          <p className="text-xs font-semibold text-slate-500">Akun Aktif</p>
          <p className="mt-1 text-2xl font-extrabold text-emerald-700">{stats.active}</p>
        </div>
        <div className="rounded-2xl border border-slate-200 bg-white p-3.5">
          <p className="text-xs font-semibold text-slate-500">Akun Terkunci</p>
          <p className={`mt-1 text-2xl font-extrabold ${stats.locked > 0 ? 'text-amber-600' : 'text-slate-900'}`}>
            {stats.locked}
          </p>
        </div>
        <div className="rounded-2xl border border-slate-200 bg-white p-3.5">
          <p className="text-xs font-semibold text-slate-500">Sesi Login Aktif</p>
          <p className="mt-1 text-2xl font-extrabold text-sky-700">{stats.activeSessions}</p>
        </div>
      </div>

      {/* Alerts */}
      {error && (
        <div className="flex items-start gap-2 rounded-xl border border-rose-200 bg-rose-50 px-3.5 py-2.5 text-sm text-rose-800">
          <AlertCircle className="mt-0.5 h-4 w-4 shrink-0 text-rose-600" />
          <span>{error}</span>
        </div>
      )}
      {notice && (
        <div className="flex items-start gap-2 rounded-xl border border-emerald-200 bg-emerald-50 px-3.5 py-2.5 text-sm text-emerald-800">
          <CheckCircle2 className="mt-0.5 h-4 w-4 shrink-0 text-emerald-600" />
          <span>{notice}</span>
        </div>
      )}

      {/* Sub-Section Tabs (Grid 2x3 Mobile -> 3x2 Tablet -> Single Row Desktop) */}
      <div
        role="tablist"
        aria-label="Menu pengaturan admin"
        className="grid grid-cols-2 gap-1.5 rounded-2xl border border-brand-amber-soft bg-white p-1.5 shadow-sm sm:grid-cols-3 lg:inline-flex lg:flex-wrap lg:gap-1 lg:p-1"
      >
        <button
          type="button"
          role="tab"
          aria-selected={section === 'users'}
          onClick={() => setSection('users')}
          className={`inline-flex min-h-[44px] items-center justify-center gap-1.5 rounded-xl px-3 text-xs font-bold transition focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange sm:min-h-[38px] lg:rounded-lg ${
            section === 'users'
              ? 'bg-brand-orange text-white shadow-sm'
              : 'text-brand-brown/80 hover:bg-brand-cream'
          }`}
        >
          <Users className="h-3.5 w-3.5 shrink-0" />
          <span className="tabular-nums">Pengguna ({users.length})</span>
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={section === 'sessions'}
          onClick={() => setSection('sessions')}
          className={`inline-flex min-h-[44px] items-center justify-center gap-1.5 rounded-xl px-3 text-xs font-bold transition focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange sm:min-h-[38px] lg:rounded-lg ${
            section === 'sessions'
              ? 'bg-brand-orange text-white shadow-sm'
              : 'text-brand-brown/80 hover:bg-brand-cream'
          }`}
        >
          <Clock className="h-3.5 w-3.5 shrink-0" />
          <span>Riwayat Login</span>
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={section === 'events'}
          onClick={() => setSection('events')}
          className={`inline-flex min-h-[44px] items-center justify-center gap-1.5 rounded-xl px-3 text-xs font-bold transition focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange sm:min-h-[38px] lg:rounded-lg ${
            section === 'events'
              ? 'bg-brand-orange text-white shadow-sm'
              : 'text-brand-brown/80 hover:bg-brand-cream'
          }`}
        >
          <History className="h-3.5 w-3.5 shrink-0" />
          <span>Log Keamanan</span>
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={section === 'receipt'}
          onClick={() => setSection('receipt')}
          className={`inline-flex min-h-[44px] items-center justify-center gap-1.5 rounded-xl px-3 text-xs font-bold transition focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange sm:min-h-[38px] lg:rounded-lg ${
            section === 'receipt'
              ? 'bg-brand-orange text-white shadow-sm'
              : 'text-brand-brown/80 hover:bg-brand-cream'
          }`}
        >
          <Receipt className="h-3.5 w-3.5 shrink-0" />
          <span>Struk Nota</span>
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={section === 'payment'}
          onClick={() => setSection('payment')}
          className={`inline-flex min-h-[44px] items-center justify-center gap-1.5 rounded-xl px-3 text-xs font-bold transition focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange sm:min-h-[38px] lg:rounded-lg ${
            section === 'payment'
              ? 'bg-brand-orange text-white shadow-sm'
              : 'text-brand-brown/80 hover:bg-brand-cream'
          }`}
        >
          <Banknote className="h-3.5 w-3.5 shrink-0" />
          <span>Min. Bayar</span>
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={section === 'email'}
          onClick={() => setSection('email')}
          className={`inline-flex min-h-[44px] items-center justify-center gap-1.5 rounded-xl px-3 text-xs font-bold transition focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange sm:min-h-[38px] lg:rounded-lg ${
            section === 'email'
              ? 'bg-brand-orange text-white shadow-sm'
              : 'text-brand-brown/80 hover:bg-brand-cream'
          }`}
        >
          <Mail className="h-3.5 w-3.5 shrink-0" />
          <span>Laporan Email</span>
        </button>
      </div>

      {/* SECTION 1: USERS */}
      {section === 'users' && (
        <div className="space-y-3">
          {users.map((u) => {
            const badge = roleBadge(u.role);
            return (
              <div
                key={u.id}
                className={`rounded-2xl border bg-white p-4 shadow-sm ${
                  u.is_locked ? 'border-amber-300 bg-amber-50/30' : 'border-slate-200'
                }`}
              >
                <div className="flex flex-wrap items-start justify-between gap-3">
                  <div className="min-w-0 space-y-1">
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="text-sm font-extrabold text-slate-900">
                        {u.full_name}
                      </span>
                      <span className="font-mono text-xs text-slate-500">@{u.username}</span>
                      <span
                        className={`rounded-full border px-2 py-0.5 text-[11px] font-bold ${badge.cls}`}
                      >
                        {badge.label}
                      </span>
                      {u.is_env_admin && (
                        <span className="inline-flex items-center gap-1 rounded-full bg-slate-100 px-2 py-0.5 text-[10px] font-bold text-slate-600">
                          <Shield className="h-3 w-3" />
                          ENV
                        </span>
                      )}
                      {!u.is_active && (
                        <span className="rounded-full bg-slate-200 px-2 py-0.5 text-[11px] font-bold text-slate-600">
                          Nonaktif
                        </span>
                      )}
                      {u.is_locked && (
                        <span className="inline-flex items-center gap-1 rounded-full bg-amber-100 px-2 py-0.5 text-[11px] font-bold text-amber-800">
                          <Lock className="h-3 w-3" />
                          Terkunci ({u.failed_login_attempts}x gagal)
                        </span>
                      )}
                    </div>

                    <div className="flex flex-wrap gap-x-5 gap-y-1 text-xs text-slate-500">
                      <span>
                        <strong className="font-semibold text-slate-700">Login terakhir:</strong>{' '}
                        {formatDateTimeSeconds(u.last_login_at)}
                      </span>
                      <span>
                        <strong className="font-semibold text-slate-700">Logout terakhir:</strong>{' '}
                        {formatDateTimeSeconds(u.last_logout_at)}
                      </span>
                    </div>

                    {u.is_locked && (
                      <p className="flex items-center gap-1 text-xs font-medium text-amber-800">
                        <ShieldAlert className="h-3.5 w-3.5 shrink-0" />
                        {u.locked_until
                          ? `Terkunci otomatis hingga ${formatDateTimeSeconds(u.locked_until)}`
                          : 'Terkunci permanen hingga dibuka oleh Admin'}
                      </p>
                    )}
                  </div>

                  {/* Actions */}
                  <div className="flex flex-wrap items-center gap-2">
                    {u.is_locked && (
                      <button
                        type="button"
                        onClick={() => void handleUnlockUser(u)}
                        className="inline-flex h-9 items-center gap-1.5 rounded-xl bg-amber-500 px-3 text-xs font-bold text-white hover:bg-amber-600"
                      >
                        <Unlock className="h-3.5 w-3.5" />
                        <span>Buka Kunci</span>
                      </button>
                    )}
                    <button
                      type="button"
                      onClick={() => openEditModal(u)}
                      className="inline-flex h-9 items-center gap-1.5 rounded-xl border border-slate-200 bg-white px-3 text-xs font-semibold text-slate-700 hover:bg-slate-50"
                    >
                      <Edit3 className="h-3.5 w-3.5" />
                      <span>Edit</span>
                    </button>
                    {!u.is_env_admin && (
                      <button
                        type="button"
                        onClick={() => {
                          setResetTarget(u);
                          setResetPasswordVal('');
                          setError(null);
                        }}
                        className="inline-flex h-9 items-center gap-1.5 rounded-xl border border-slate-200 bg-white px-3 text-xs font-semibold text-slate-700 hover:bg-slate-50"
                      >
                        <KeyRound className="h-3.5 w-3.5" />
                        <span>Reset Password</span>
                      </button>
                    )}
                  </div>
                </div>
              </div>
            );
          })}
        </div>
      )}

      {/* SECTION 2: LOGIN / LOGOUT SESSIONS */}
      {section === 'sessions' && (
        <div className="overflow-hidden rounded-2xl border border-slate-200 bg-white shadow-sm">
          {retentionPolicy && (
            <div className="flex items-start gap-2 border-b border-brand-amber-soft/70 bg-brand-cream/60 px-4 py-2.5 text-xs text-brand-brown">
              <Clock className="mt-0.5 h-3.5 w-3.5 shrink-0 text-brand-orange-dark" />
              <p>
                Retensi otomatis: riwayat sesi logout/kedaluwarsa &gt;{' '}
                <strong className="tabular-nums">{retentionPolicy.session_retention_days} hari</strong>{' '}
                dibersihkan tiap {retentionPolicy.cleanup_interval_hours} jam (sesi aktif tidak pernah dihapus)
                {' · '}env{' '}
                <code className="rounded bg-white/90 px-1 py-0.5 font-mono text-[11px] text-brand-brown">
                  SESSION_RETENTION_DAYS
                </code>
              </p>
            </div>
          )}
          <div className="flex flex-col gap-2 border-b border-slate-200/80 bg-slate-50/70 px-4 py-3 sm:flex-row sm:flex-wrap sm:items-center">
            <div className="relative w-full sm:min-w-[220px] sm:flex-1">
              <Search className="pointer-events-none absolute left-3 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-slate-400" />
              <input
                type="text"
                aria-label="Cari riwayat sesi"
                value={sessionsQuery}
                onChange={(e) => {
                  setSessionsQuery(e.target.value);
                  setSessionsPage(1);
                }}
                placeholder="Cari username, nama, IP, atau perangkat..."
                className="h-10 w-full rounded-xl border border-slate-200 bg-white pl-9 pr-8 text-xs text-slate-800 placeholder:text-slate-400 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange"
              />
              {sessionsQuery && (
                <button
                  type="button"
                  aria-label="Hapus pencarian sesi"
                  onClick={() => {
                    setSessionsQuery('');
                    setSessionsPage(1);
                  }}
                  className="absolute right-2 top-1/2 -translate-y-1/2 rounded-md p-1 text-slate-400 hover:bg-slate-100 hover:text-slate-700"
                >
                  <X className="h-3.5 w-3.5" />
                </button>
              )}
            </div>
            <div className="grid grid-cols-2 gap-2 sm:flex sm:items-center">
              <select
                aria-label="Filter pengguna sesi"
                value={filterUserId}
                onChange={(e) => {
                  setFilterUserId(e.target.value);
                  setSessionsPage(1);
                  setEventsPage(1);
                }}
                className="h-10 w-full min-w-0 rounded-xl border border-slate-200 bg-white px-2.5 text-xs font-semibold text-slate-700 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange sm:w-auto sm:px-3"
              >
                <option value="">Semua Pengguna</option>
                {users.map((u) => (
                  <option key={u.id} value={u.id}>
                    {u.full_name} (@{u.username})
                  </option>
                ))}
              </select>
              <select
                aria-label="Filter status sesi"
                value={sessionsStatus}
                onChange={(e) => {
                  setSessionsStatus(e.target.value);
                  setSessionsPage(1);
                }}
                className="h-10 w-full min-w-0 rounded-xl border border-slate-200 bg-white px-2.5 text-xs font-semibold text-slate-700 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange sm:w-auto sm:px-3"
              >
                <option value="">Semua Status</option>
                <option value="ACTIVE">Aktif</option>
                <option value="LOGGED_OUT">Sudah Logout</option>
                <option value="EXPIRED">Kedaluwarsa</option>
              </select>
            </div>
          </div>
          <div className={`overflow-x-auto transition-opacity duration-150 ${loadingSessions ? 'opacity-60' : ''}`}>
            <table className="min-w-full divide-y divide-slate-200 text-left text-xs">
              <thead className="bg-slate-50 text-[11px] font-bold uppercase tracking-wide text-slate-500">
                <tr>
                  <th className="px-4 py-3">Pengguna</th>
                  <th className="px-4 py-3">Peran</th>
                  <th className="px-4 py-3">Waktu Login</th>
                  <th className="px-4 py-3">Waktu Logout</th>
                  <th className="px-4 py-3">Status</th>
                  <th className="px-4 py-3">IP</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-slate-100">
                {sessions.length === 0 ? (
                  <tr>
                    <td colSpan={6} className="px-4 py-8 text-center text-slate-500">
                      {sessionsQuery || sessionsStatus || filterUserId ? (
                        <div className="flex flex-col items-center gap-2">
                          <span>Tidak ada riwayat sesi yang cocok dengan filter saat ini.</span>
                          <button
                            type="button"
                            onClick={() => {
                              setSessionsQuery('');
                              setSessionsStatus('');
                              setFilterUserId('');
                              setSessionsPage(1);
                            }}
                            className="inline-flex h-8 items-center rounded-lg border border-slate-200 bg-white px-3 text-xs font-bold text-slate-700 hover:bg-slate-50"
                          >
                            Reset Filter
                          </button>
                        </div>
                      ) : (
                        'Belum ada riwayat sesi login.'
                      )}
                    </td>
                  </tr>
                ) : (
                  sessions.map((s) => {
                    const badge = roleBadge(s.role);
                    return (
                      <tr key={s.id} className="hover:bg-slate-50/70">
                        <td className="px-4 py-3">
                          <div className="font-bold text-slate-900">{s.full_name}</div>
                          <div className="font-mono text-[11px] text-slate-500">@{s.username}</div>
                        </td>
                        <td className="px-4 py-3">
                          <span className={`rounded-full border px-2 py-0.5 text-[11px] font-bold ${badge.cls}`}>
                            {badge.label}
                          </span>
                        </td>
                        <td className="whitespace-nowrap px-4 py-3 font-medium text-slate-800">
                          {formatDateTimeSeconds(s.login_at)}
                        </td>
                        <td className="whitespace-nowrap px-4 py-3 text-slate-600">
                          {s.logout_at ? formatDateTimeSeconds(s.logout_at) : '—'}
                        </td>
                        <td className="px-4 py-3">{sessionStatusBadge(s.status)}</td>
                        <td className="whitespace-nowrap px-4 py-3 font-mono text-[11px] text-slate-500">
                          {s.ip_address || '—'}
                        </td>
                      </tr>
                    );
                  })
                )}
              </tbody>
            </table>
          </div>
          <PaginationBar
            page={sessionsPage}
            totalPages={sessionsTotalPages}
            total={sessionsTotal}
            limit={20}
            loading={loadingSessions}
            onPageChange={setSessionsPage}
          />
        </div>
      )}

      {/* SECTION 3: SECURITY AUDIT EVENTS */}
      {section === 'events' && (
        <div className="overflow-hidden rounded-2xl border border-slate-200 bg-white shadow-sm">
          {retentionPolicy && (
            <div className="flex items-start gap-2 border-b border-brand-amber-soft/70 bg-brand-cream/60 px-4 py-2.5 text-xs text-brand-brown">
              <History className="mt-0.5 h-3.5 w-3.5 shrink-0 text-brand-orange-dark" />
              <p>
                Retensi otomatis: log keamanan &gt;{' '}
                <strong className="tabular-nums">{retentionPolicy.auth_events_retention_days} hari</strong>{' '}
                dibersihkan tiap {retentionPolicy.cleanup_interval_hours} jam · env{' '}
                <code className="rounded bg-white/90 px-1 py-0.5 font-mono text-[11px] text-brand-brown">
                  AUTH_EVENTS_RETENTION_DAYS
                </code>
              </p>
            </div>
          )}
          <div className="flex flex-col gap-2 border-b border-slate-200/80 bg-slate-50/70 px-4 py-3 sm:flex-row sm:flex-wrap sm:items-center">
            <div className="relative w-full sm:min-w-[220px] sm:flex-1">
              <Search className="pointer-events-none absolute left-3 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-slate-400" />
              <input
                type="text"
                aria-label="Cari log keamanan"
                value={eventsQuery}
                onChange={(e) => {
                  setEventsQuery(e.target.value);
                  setEventsPage(1);
                }}
                placeholder="Cari username, keterangan, atau IP..."
                className="h-10 w-full rounded-xl border border-slate-200 bg-white pl-9 pr-8 text-xs text-slate-800 placeholder:text-slate-400 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange"
              />
              {eventsQuery && (
                <button
                  type="button"
                  aria-label="Hapus pencarian log keamanan"
                  onClick={() => {
                    setEventsQuery('');
                    setEventsPage(1);
                  }}
                  className="absolute right-2 top-1/2 -translate-y-1/2 rounded-md p-1 text-slate-400 hover:bg-slate-100 hover:text-slate-700"
                >
                  <X className="h-3.5 w-3.5" />
                </button>
              )}
            </div>
            <div className="grid grid-cols-2 gap-2 sm:flex sm:items-center">
              <select
                aria-label="Filter pengguna log keamanan"
                value={filterUserId}
                onChange={(e) => {
                  setFilterUserId(e.target.value);
                  setSessionsPage(1);
                  setEventsPage(1);
                }}
                className="h-10 w-full min-w-0 rounded-xl border border-slate-200 bg-white px-2.5 text-xs font-semibold text-slate-700 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange sm:w-auto sm:px-3"
              >
                <option value="">Semua Pengguna</option>
                {users.map((u) => (
                  <option key={u.id} value={u.id}>
                    {u.full_name} (@{u.username})
                  </option>
                ))}
              </select>
              <select
                aria-label="Filter aktivitas keamanan"
                value={eventsType}
                onChange={(e) => {
                  setEventsType(e.target.value);
                  setEventsPage(1);
                }}
                className="h-10 w-full min-w-0 rounded-xl border border-slate-200 bg-white px-2.5 text-xs font-semibold text-slate-700 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange sm:w-auto sm:px-3"
              >
                <option value="">Semua Aktivitas</option>
                <option value="LOGIN_SUCCESS">Login Berhasil</option>
                <option value="LOGOUT">Logout</option>
                <option value="LOGIN_FAILED">Login Gagal</option>
                <option value="ACCOUNT_LOCKED">Akun Terkunci</option>
                <option value="ACCOUNT_UNLOCKED">Kunci Dibuka</option>
              </select>
            </div>
          </div>
          <div className={`overflow-x-auto transition-opacity duration-150 ${loadingEvents ? 'opacity-60' : ''}`}>
            <table className="min-w-full divide-y divide-slate-200 text-left text-xs">
              <thead className="bg-slate-50 text-[11px] font-bold uppercase tracking-wide text-slate-500">
                <tr>
                  <th className="px-4 py-3">Waktu</th>
                  <th className="px-4 py-3">Username</th>
                  <th className="px-4 py-3">Aktivitas</th>
                  <th className="px-4 py-3">Keterangan</th>
                  <th className="px-4 py-3">IP</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-slate-100">
                {events.length === 0 ? (
                  <tr>
                    <td colSpan={5} className="px-4 py-8 text-center text-slate-500">
                      {eventsQuery || eventsType || filterUserId ? (
                        <div className="flex flex-col items-center gap-2">
                          <span>Tidak ada log keamanan yang cocok dengan filter saat ini.</span>
                          <button
                            type="button"
                            onClick={() => {
                              setEventsQuery('');
                              setEventsType('');
                              setFilterUserId('');
                              setEventsPage(1);
                            }}
                            className="inline-flex h-8 items-center rounded-lg border border-slate-200 bg-white px-3 text-xs font-bold text-slate-700 hover:bg-slate-50"
                          >
                            Reset Filter
                          </button>
                        </div>
                      ) : (
                        'Belum ada log keamanan.'
                      )}
                    </td>
                  </tr>
                ) : (
                  events.map((ev) => (
                    <tr key={ev.id} className="hover:bg-slate-50/70">
                      <td className="whitespace-nowrap px-4 py-3 text-slate-700">
                        {formatDateTimeSeconds(ev.created_at)}
                      </td>
                      <td className="px-4 py-3 font-mono font-semibold text-slate-900">
                        {ev.username}
                      </td>
                      <td className="px-4 py-3">{eventBadge(ev.event_type)}</td>
                      <td className="px-4 py-3 text-slate-600">{ev.detail}</td>
                      <td className="whitespace-nowrap px-4 py-3 font-mono text-[11px] text-slate-500">
                        {ev.ip_address || '—'}
                      </td>
                    </tr>
                  ))
                )}
              </tbody>
            </table>
          </div>
          <PaginationBar
            page={eventsPage}
            totalPages={eventsTotalPages}
            total={eventsTotal}
            limit={20}
            loading={loadingEvents}
            onPageChange={setEventsPage}
          />
        </div>
      )}

      {/* SECTION: RECEIPT HEADER & FOOTER */}
      {section === 'receipt' && (
        <div className="grid gap-4 lg:grid-cols-12">
          <form
            onSubmit={handleSaveReceiptSettings}
            className="space-y-4 rounded-2xl border border-brand-amber-soft bg-white p-4 shadow-sm sm:p-5 lg:col-span-7"
          >
            <div>
              <h3 className="text-sm font-extrabold text-brand-brown">
                Konfigurasi Header &amp; Footer Struk Nota
              </h3>
              <p className="mt-0.5 text-xs text-brand-brown/70">
                Perubahan langsung berlaku untuk cetak printer thermal 58mm (BLE / RawBT) dan preview browser tanpa perlu compile ulang aplikasi.
              </p>
            </div>

            <div>
              <div className="mb-1 flex items-center justify-between">
                <label className="text-xs font-bold text-brand-brown">
                  Header Nota (Baris 1 dicetak tebal)
                </label>
                <span className="text-[11px] tabular-nums text-brand-brown/55">
                  {receiptHeader.length}/300
                </span>
              </div>
              <textarea
                rows={3}
                maxLength={300}
                value={receiptHeader}
                onChange={(e) => setReceiptHeader(e.target.value)}
                placeholder={'Nasi Uduk 22 Kosambi - Mpok Indri\nJl. Kosambi No. 22, Jakarta\nWA: 0812-xxxx-xxxx'}
                className="w-full rounded-xl border border-brand-amber-soft bg-white px-3.5 py-2.5 text-sm text-brand-brown focus:border-brand-orange focus:outline-none"
              />
              <p className="mt-1 text-[11px] text-brand-brown/60">
                Bisa beberapa baris (maks. 8 baris). Gaya Tebal &amp; Ukuran Font di bawah berlaku untuk baris pertama; baris berikutnya dicetak normal (cocok untuk alamat/WA).
              </p>
            </div>

            <div className="grid gap-3 rounded-xl border border-brand-amber-soft/80 bg-brand-cream/40 p-3.5 sm:grid-cols-2">
              <div>
                <label className="mb-1 block text-xs font-bold text-brand-brown">
                  Ukuran Font Baris 1 Header
                </label>
                <select
                  value={receiptHeaderFontSize}
                  onChange={(e) =>
                    setReceiptHeaderFontSize(e.target.value as ReceiptHeaderFontSize)
                  }
                  className="h-10 w-full rounded-xl border border-brand-amber-soft bg-white px-3 text-xs font-bold text-brand-brown focus:border-brand-orange focus:outline-none"
                >
                  <option value="normal">Normal (1x1 • 32 kar/baris)</option>
                  <option value="tall">Tinggi (1x2 • 32 kar/baris)</option>
                  <option value="wide">Lebar (2x1 • 16 kar/baris)</option>
                  <option value="large">Besar (2x2 • 16 kar/baris)</option>
                </select>
              </div>
              <div className="flex items-end">
                <label className="flex h-10 w-full cursor-pointer items-center gap-2.5 rounded-xl border border-brand-amber-soft bg-white px-3 text-xs font-bold text-brand-brown">
                  <input
                    type="checkbox"
                    checked={receiptHeaderBold}
                    onChange={(e) => setReceiptHeaderBold(e.target.checked)}
                    className="h-4 w-4 accent-brand-orange"
                  />
                  <span>Cetak Tebal (Bold + Double-Strike)</span>
                </label>
              </div>
            </div>

            <div>
              <div className="mb-1 flex items-center justify-between">
                <label className="text-xs font-bold text-brand-brown">
                  Footer Nota (Opsional)
                </label>
                <span className="text-[11px] tabular-nums text-brand-brown/55">
                  {receiptFooter.length}/300
                </span>
              </div>
              <textarea
                rows={3}
                maxLength={300}
                value={receiptFooter}
                onChange={(e) => setReceiptFooter(e.target.value)}
                placeholder={'Terima kasih atas kunjungan Anda!\nIG: @nasiuduk22kosambi'}
                className="w-full rounded-xl border border-brand-amber-soft bg-white px-3.5 py-2.5 text-sm text-brand-brown focus:border-brand-orange focus:outline-none"
              />
              <p className="mt-1 text-[11px] text-brand-brown/60">
                Kosongkan jika tidak ingin mencetak pesan di bagian bawah struk.
              </p>
            </div>

            {/* Review QR Section */}
            <div className="space-y-3 rounded-xl border border-brand-amber-soft/90 bg-brand-cream/40 p-3.5">
              <div className="flex items-start justify-between gap-3">
                <div>
                  <h4 className="text-xs font-extrabold text-brand-brown">
                    Bagian Ulasan Pelanggan (QR Review di Bawah Footer)
                  </h4>
                  <p className="mt-0.5 text-[11px] text-brand-brown/70">
                    Cetak QR link ulasan (Google Maps / IG / WhatsApp) khusus pada struk LUNAS.
                  </p>
                </div>
                <label className="inline-flex shrink-0 cursor-pointer items-center gap-2 rounded-xl border border-brand-amber-soft bg-white px-3 py-1.5 text-xs font-bold text-brand-brown">
                  <input
                    type="checkbox"
                    checked={receiptReviewEnabled}
                    onChange={(e) => setReceiptReviewEnabled(e.target.checked)}
                    className="h-4 w-4 accent-brand-orange"
                  />
                  <span>{receiptReviewEnabled ? 'Aktif' : 'Nonaktif'}</span>
                </label>
              </div>

              {receiptReviewEnabled && (
                <div className="rounded-xl border border-amber-300 bg-amber-50 px-3 py-2 text-[11px] font-medium text-amber-900">
                  Saat Bagian Ulasan aktif, <strong>pemberian voucher (otomatis &amp; manual) dijeda sementara</strong> agar struk 58mm tidak mencetak 2 QR. Pelanggan yang sudah memiliki voucher tetap dapat menukarnya saat bayar.
                </div>
              )}

              <div>
                <div className="mb-1 flex items-center justify-between">
                  <label className="text-xs font-bold text-brand-brown">
                    Teks Ajakan Ulasan (Opsional)
                  </label>
                  <span className="text-[11px] tabular-nums text-brand-brown/55">
                    {receiptReviewText.length}/160
                  </span>
                </div>
                <textarea
                  rows={2}
                  maxLength={160}
                  value={receiptReviewText}
                  onChange={(e) => setReceiptReviewText(e.target.value)}
                  placeholder="Suka makanan kami? Scan untuk beri ulasan di Google!"
                  className="w-full rounded-xl border border-brand-amber-soft bg-white px-3 py-2 text-sm text-brand-brown focus:border-brand-orange focus:outline-none"
                />
              </div>

              <div>
                <div className="mb-1 flex items-center justify-between">
                  <label className="text-xs font-bold text-brand-brown">
                    Link URL Ulasan {receiptReviewEnabled ? '*' : '(Opsional)'}
                  </label>
                  <span className="text-[11px] tabular-nums text-brand-brown/55">
                    {receiptReviewUrl.length}/200
                  </span>
                </div>
                <input
                  type="url"
                  maxLength={200}
                  value={receiptReviewUrl}
                  onChange={(e) => setReceiptReviewUrl(e.target.value)}
                  placeholder="https://g.page/r/..."
                  className="h-10 w-full rounded-xl border border-brand-amber-soft bg-white px-3 font-mono text-xs text-brand-brown focus:border-brand-orange focus:outline-none"
                />
                <p className="mt-1 text-[11px] text-brand-brown/60">
                  Gunakan tautan pendek (mis. <code>https://g.page/r/...</code> atau <code>https://maps.app.goo.gl/...</code>) agar QR 58mm cepat dipindai.
                </p>
              </div>
            </div>

            <div className="flex flex-wrap items-center justify-between gap-2 pt-1">
              <span className="text-[11px] text-brand-brown/60">
                {receiptUpdatedMeta?.at
                  ? `Terakhir diubah ${formatDateTimeSeconds(receiptUpdatedMeta.at)} oleh @${receiptUpdatedMeta.by || 'system'}`
                  : 'Menggunakan pengaturan default'}
              </span>
              <button
                type="submit"
                disabled={savingReceipt}
                className="inline-flex h-11 items-center gap-2 rounded-xl bg-brand-orange px-4 text-xs font-extrabold text-white shadow-sm hover:bg-brand-orange-dark disabled:opacity-60 sm:text-sm"
              >
                <Save className="h-4 w-4" />
                <span>{savingReceipt ? 'Menyimpan...' : 'Simpan Pengaturan Nota'}</span>
              </button>
            </div>
          </form>

          {/* Live 58mm Thermal Preview */}
          <div className="rounded-2xl border border-brand-amber-soft bg-brand-cream/60 p-4 sm:p-5 lg:col-span-5">
            <p className="mb-3 text-xs font-extrabold uppercase tracking-wide text-brand-brown/75">
              Preview Struk 58mm (32 Karakter)
            </p>
            <div className="mx-auto max-w-[240px] rounded-xl border border-brand-amber-soft bg-white p-4 font-mono text-[11px] text-slate-900 shadow-sm">
              <div className="border-b border-dashed border-slate-400 pb-2 text-center">
                {(receiptHeader.trim() || STORE_NAME)
                  .split('\n')
                  .map((l) => l.trim())
                  .filter(Boolean)
                  .map((line, idx) => (
                    <p
                      key={idx}
                      className={
                        idx === 0
                          ? `uppercase ${
                              receiptHeaderFontSize === 'normal'
                                ? 'text-xs'
                                : receiptHeaderFontSize === 'wide'
                                  ? 'text-sm tracking-widest'
                                  : receiptHeaderFontSize === 'large'
                                    ? 'text-base leading-tight tracking-wide'
                                    : 'text-sm leading-snug tracking-wide'
                            } ${receiptHeaderBold ? 'font-extrabold' : 'font-normal'}`
                          : 'text-[10px] text-slate-600'
                      }
                    >
                      {line}
                    </p>
                  ))}
              </div>
              <div className="space-y-0.5 border-b border-dashed border-slate-400 py-2 text-[10px] text-slate-600">
                <div className="flex justify-between">
                  <span>No. Nota</span>
                  <span className="font-bold text-slate-900">ND-001</span>
                </div>
                <div className="flex justify-between">
                  <span>Status</span>
                  <span className="font-bold text-slate-900">LUNAS</span>
                </div>
              </div>
              <div className="border-b border-dashed border-slate-400 py-2 text-[10px]">
                <div className="flex justify-between font-semibold">
                  <span>Nasi Uduk Komplit</span>
                  <span>Rp18.000</span>
                </div>
                <div className="text-slate-500">1 x Rp18.000</div>
              </div>
              <div className="flex justify-between pt-2 text-xs font-bold">
                <span>TOTAL</span>
                <span>Rp18.000</span>
              </div>
              {receiptFooter.trim() && (
                <div className="mt-3 whitespace-pre-line border-t border-dashed border-slate-400 pt-2 text-center text-[10px] text-slate-600">
                  {receiptFooter.trim()}
                </div>
              )}
              {receiptReviewEnabled && receiptReviewUrl.trim() && (
                <div className="mt-3 space-y-1 border-t border-dashed border-slate-400 pt-2 text-center text-[10px] text-slate-700">
                  {receiptReviewText.trim() ? (
                    <p className="whitespace-pre-line font-semibold text-slate-800">
                      {receiptReviewText.trim()}
                    </p>
                  ) : (
                    <p className="font-bold uppercase tracking-wide text-slate-900">
                      Beri Ulasan untuk Kami
                    </p>
                  )}
                  <div className="mx-auto rounded-lg border border-dashed border-slate-400 bg-slate-50 px-2 py-1.5">
                    <p className="font-bold uppercase text-slate-800">[QR Code Ulasan 58mm]</p>
                    <p className="mt-0.5 break-all font-mono text-[9px] text-slate-600">
                      {receiptReviewUrl.trim()}
                    </p>
                  </div>
                </div>
              )}
            </div>
          </div>
        </div>
      )}

      {/* SECTION: MINIMUM PAYMENT SETTINGS */}
      {section === 'payment' && (
        <form
          onSubmit={handleSavePaymentSettings}
          className="max-w-xl space-y-4 rounded-2xl border border-brand-amber-soft bg-white p-4 shadow-sm sm:p-5"
        >
          <div>
            <h3 className="text-sm font-extrabold text-brand-brown">
              Pengaturan Minimal Pembayaran
            </h3>
            <p className="mt-0.5 text-xs text-brand-brown/70">
              Atur batas minimal total bayar untuk masing-masing cara bayar. Jika dikosongkan, otomatis minimal Rp 1 (nota tidak boleh gratis / Rp 0).
            </p>
          </div>

          <div className="grid gap-3 sm:grid-cols-2">
            <div>
              <label
                htmlFor={minCashInputId}
                className="mb-1 block text-xs font-bold text-brand-brown"
              >
                Minimal Bayar Tunai (Rp)
              </label>
              <input
                id={minCashInputId}
                type="text"
                inputMode="numeric"
                value={minCashInput}
                onChange={(e) => setMinCashInput(formatThousandsInput(e.target.value))}
                placeholder="1"
                className="h-11 w-full rounded-xl border border-brand-amber-soft bg-white px-3.5 text-sm font-bold tabular-nums text-brand-brown focus:border-brand-orange focus:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange"
              />
            </div>
            <div>
              <label
                htmlFor={minQrisInputId}
                className="mb-1 block text-xs font-bold text-brand-brown"
              >
                Minimal Bayar QRIS (Rp)
              </label>
              <input
                id={minQrisInputId}
                type="text"
                inputMode="numeric"
                value={minQrisInput}
                onChange={(e) => setMinQrisInput(formatThousandsInput(e.target.value))}
                placeholder="1"
                className="h-11 w-full rounded-xl border border-brand-amber-soft bg-white px-3.5 text-sm font-bold tabular-nums text-brand-brown focus:border-brand-orange focus:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange"
              />
            </div>
          </div>

          <div className="rounded-xl border border-amber-200 bg-amber-50/60 px-3.5 py-2.5 text-xs text-brand-brown/85">
            Promo atau voucher yang membuat sisa tagihan di bawah batas terendah antara Tunai dan QRIS akan langsung ditolak saat dipasang.
          </div>

          <div className="flex flex-wrap items-center justify-between gap-2 pt-1">
            <span className="text-[11px] text-brand-brown/60">
              {paymentUpdatedMeta?.at
                ? `Terakhir diubah ${formatDateTimeSeconds(paymentUpdatedMeta.at)} oleh @${paymentUpdatedMeta.by || 'system'}`
                : 'Menggunakan pengaturan default (Rp 1)'}
            </span>
            <button
              type="submit"
              disabled={savingPayment}
              className="inline-flex h-11 items-center gap-2 rounded-xl bg-brand-orange px-4 text-xs font-extrabold text-white shadow-sm hover:bg-brand-orange-dark disabled:opacity-60 sm:text-sm"
            >
              <Save className="h-4 w-4" />
              <span>{savingPayment ? 'Menyimpan...' : 'Simpan Pengaturan'}</span>
            </button>
          </div>
        </form>
      )}

      {/* SECTION: DAILY EMAIL PDF REPORT SETTINGS & LOGS */}
      {section === 'email' && (
        <AdminEmailReportSection onError={setError} onNotice={setNotice} />
      )}

      {/* CREATE USER MODAL */}
      <BottomSheet
        open={createOpen}
        title="Tambah Pengguna Baru"
        subtitle="Pengguna baru akan login melalui halaman login yang sama."
        onClose={() => setCreateOpen(false)}
        footer={
          <div className="grid grid-cols-2 gap-2.5">
            <button
              type="button"
              onClick={() => setCreateOpen(false)}
              className="h-11 rounded-xl border border-slate-200 bg-white text-sm font-semibold text-slate-700"
            >
              Batal
            </button>
            <button
              type="button"
              disabled={saving}
              onClick={() => void handleCreateUser()}
              className="h-11 rounded-xl bg-emerald-600 text-sm font-bold text-white hover:bg-emerald-700 disabled:opacity-60"
            >
              {saving ? 'Menyimpan...' : 'Simpan Pengguna'}
            </button>
          </div>
        }
      >
        <form onSubmit={handleCreateUser} className="space-y-3.5">
          <div>
            <label className="mb-1 block text-xs font-semibold text-slate-700">Username</label>
            <input
              type="text"
              value={newUsername}
              onChange={(e) => setNewUsername(e.target.value)}
              placeholder="cth: budi_pelayan"
              className="h-11 w-full rounded-xl border border-slate-200 px-3.5 text-sm focus:border-emerald-500 focus:outline-none"
              autoFocus
            />
          </div>
          <div>
            <label className="mb-1 block text-xs font-semibold text-slate-700">Nama Lengkap</label>
            <input
              type="text"
              value={newFullName}
              onChange={(e) => setNewFullName(e.target.value)}
              placeholder="cth: Budi Santoso"
              className="h-11 w-full rounded-xl border border-slate-200 px-3.5 text-sm focus:border-emerald-500 focus:outline-none"
            />
          </div>
          <div>
            <label className="mb-1 block text-xs font-semibold text-slate-700">Peran (Role)</label>
            <select
              value={newRole}
              onChange={(e) => setNewRole(e.target.value as UserRole)}
              className="h-11 w-full rounded-xl border border-slate-200 bg-white px-3.5 text-sm focus:border-emerald-500 focus:outline-none"
            >
              {ROLE_OPTIONS.map((opt) => (
                <option key={opt.value} value={opt.value}>
                  {opt.label} — {opt.desc}
                </option>
              ))}
            </select>
          </div>
          <div>
            <label className="mb-1 block text-xs font-semibold text-slate-700">
              Password (minimal 8 karakter)
            </label>
            <input
              type="password"
              value={newPassword}
              onChange={(e) => setNewPassword(e.target.value)}
              placeholder="Masukkan password awal"
              className="h-11 w-full rounded-xl border border-slate-200 px-3.5 text-sm focus:border-emerald-500 focus:outline-none"
            />
          </div>
        </form>
      </BottomSheet>

      {/* EDIT USER MODAL */}
      <BottomSheet
        open={Boolean(editTarget)}
        title={`Edit Pengguna: ${editTarget?.username ?? ''}`}
        subtitle={
          editTarget?.is_env_admin
            ? 'Peran dan status akun admin utama dikunci oleh environment variable.'
            : 'Perubahan peran berlaku pada permintaan berikutnya.'
        }
        onClose={() => setEditTarget(null)}
        footer={
          <div className="grid grid-cols-2 gap-2.5">
            <button
              type="button"
              onClick={() => setEditTarget(null)}
              className="h-11 rounded-xl border border-slate-200 bg-white text-sm font-semibold text-slate-700"
            >
              Batal
            </button>
            <button
              type="button"
              disabled={saving}
              onClick={() => void handleUpdateUser()}
              className="h-11 rounded-xl bg-emerald-600 text-sm font-bold text-white hover:bg-emerald-700 disabled:opacity-60"
            >
              {saving ? 'Menyimpan...' : 'Simpan Perubahan'}
            </button>
          </div>
        }
      >
        <form onSubmit={handleUpdateUser} className="space-y-3.5">
          <div>
            <label className="mb-1 block text-xs font-semibold text-slate-700">Nama Lengkap</label>
            <input
              type="text"
              value={editFullName}
              onChange={(e) => setEditFullName(e.target.value)}
              className="h-11 w-full rounded-xl border border-slate-200 px-3.5 text-sm focus:border-emerald-500 focus:outline-none"
            />
          </div>
          <div>
            <label className="mb-1 block text-xs font-semibold text-slate-700">Peran (Role)</label>
            <select
              value={editRole}
              disabled={Boolean(editTarget?.is_env_admin) || editTarget?.id === currentUser.id}
              onChange={(e) => setEditRole(e.target.value as UserRole)}
              className="h-11 w-full rounded-xl border border-slate-200 bg-white px-3.5 text-sm focus:border-emerald-500 focus:outline-none disabled:bg-slate-100 disabled:text-slate-500"
            >
              {ROLE_OPTIONS.map((opt) => (
                <option key={opt.value} value={opt.value}>
                  {opt.label} — {opt.desc}
                </option>
              ))}
            </select>
          </div>
          <label className="flex items-center gap-2.5 rounded-xl border border-slate-200 p-3 text-sm font-medium text-slate-700">
            <input
              type="checkbox"
              checked={editActive}
              disabled={Boolean(editTarget?.is_env_admin) || editTarget?.id === currentUser.id}
              onChange={(e) => setEditActive(e.target.checked)}
              className="h-4 w-4 rounded accent-emerald-600"
            />
            <span>Akun aktif (bisa login)</span>
          </label>
        </form>
      </BottomSheet>

      {/* RESET PASSWORD MODAL */}
      <BottomSheet
        open={Boolean(resetTarget)}
        title={`Reset Password: ${resetTarget?.username ?? ''}`}
        subtitle="Sesi login lama pengguna ini akan otomatis keluar dan akun akan terbuka jika sedang terkunci."
        onClose={() => setResetTarget(null)}
        footer={
          <div className="grid grid-cols-2 gap-2.5">
            <button
              type="button"
              onClick={() => setResetTarget(null)}
              className="h-11 rounded-xl border border-slate-200 bg-white text-sm font-semibold text-slate-700"
            >
              Batal
            </button>
            <button
              type="button"
              disabled={saving}
              onClick={() => void handleResetPassword()}
              className="h-11 rounded-xl bg-emerald-600 text-sm font-bold text-white hover:bg-emerald-700 disabled:opacity-60"
            >
              {saving ? 'Menyimpan...' : 'Simpan Password Baru'}
            </button>
          </div>
        }
      >
        <form onSubmit={handleResetPassword}>
          <label className="mb-1 block text-xs font-semibold text-slate-700">
            Password Baru (minimal 8 karakter)
          </label>
          <input
            type="password"
            value={resetPasswordVal}
            onChange={(e) => setResetPasswordVal(e.target.value)}
            placeholder="Masukkan password baru"
            className="h-11 w-full rounded-xl border border-slate-200 px-3.5 text-sm focus:border-emerald-500 focus:outline-none"
            autoFocus
          />
        </form>
      </BottomSheet>
    </div>
  );
}
