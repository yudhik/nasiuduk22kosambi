import { useCallback, useEffect, useRef, useState } from 'react';
import {
  Banknote,
  BarChart3,
  ChevronLeft,
  ChevronRight,
  Clock,
  Download,
  History,
  Lock,
  Mail,
  QrCode,
  RefreshCw,
  RotateCcw,
  Save,
  Search,
  TrendingUp,
  X,
} from 'lucide-react';
import { api } from '../api/client';
import { BottomSheet } from '../components/BottomSheet';
import { PaginationBar } from '../components/PaginationBar';
import type { ToastMessage } from '../components/ToastContainer';
import type {
  AnalyticsPreset,
  DailyEmailStatusResponse,
  DailyExpense,
  DailyReportResponse,
  OrderDetail,
  PerformanceAnalyticsResponse,
  StockMovement,
  StoreStatusResponse,
} from '../types';
import { formatRupiah, formatTime, formatTimestamp, todayLocalDate } from '../utils/format';

interface DailyReportPageProps {
  storeStatus: StoreStatusResponse | null;
  onToast: (title: string, description?: string, tone?: ToastMessage['tone']) => void;
}

interface PhysicalDraft {
  physical: string;
  notes: string;
}

type ReportTab = 'daily' | 'analytics';
type DailySubTab = 'summary' | 'menu' | 'stock';
type AnalyticsSubTab = 'finance' | 'patterns' | 'ops';

type DrilldownTarget =
  | {
      kind: 'orders';
      title: string;
      subtitle: string;
      orders: OrderDetail[];
      emptyText: string;
    }
  | {
      kind: 'expenses';
      title: string;
      subtitle: string;
      expenses: DailyExpense[];
    }
  | {
      kind: 'net_profit';
      title: string;
      subtitle: string;
      paidTotal: number;
      expensesTotal: number;
      netProfit: number;
      orders: OrderDetail[];
      expenses: DailyExpense[];
    }
  | {
      kind: 'menu';
      title: string;
      subtitle: string;
      menuItemId: number;
      menuName: string;
      orders: OrderDetail[];
    };

function orderStatusBadge(status: OrderDetail['status']) {
  switch (status) {
    case 'PAID':
      return { label: 'Lunas', cls: 'bg-emerald-100 text-emerald-700' };
    case 'UNPAID':
      return { label: 'Belum Bayar', cls: 'bg-amber-100 text-amber-700' };
    case 'VOIDED':
      return { label: 'Void', cls: 'bg-stone-200 text-stone-700' };
  }
}

function parseNonNegativeInt(raw: string): number | null {
  const trimmed = raw.trim();
  if (trimmed === '') return null;
  if (!/^\d+$/.test(trimmed)) return null;
  const num = Number(trimmed);
  return Number.isSafeInteger(num) && num >= 0 ? num : null;
}

function buildDraftsFromReport(rep: DailyReportResponse): Record<number, PhysicalDraft> {
  const next: Record<number, PhysicalDraft> = {};
  for (const row of rep.stock_reconciliation) {
    next[row.stock_item_id] = {
      physical: row.physical_stock === null ? '' : String(row.physical_stock),
      notes: row.notes ?? '',
    };
  }
  return next;
}

function shiftLocalDate(isoDate: string, deltaDays: number): string {
  const parts = isoDate.split('-').map(Number);
  if (parts.length !== 3 || parts.some((n) => Number.isNaN(n))) return todayLocalDate();
  const d = new Date(parts[0], parts[1] - 1, parts[2] + deltaDays);
  const y = d.getFullYear();
  const m = String(d.getMonth() + 1).padStart(2, '0');
  const day = String(d.getDate()).padStart(2, '0');
  return `${y}-${m}-${day}`;
}

function formatDurationSeconds(secs: number | null): string {
  if (secs === null) return '—';
  if (secs < 60) return `${secs} dtk`;
  const mins = Math.floor(secs / 60);
  const rem = secs % 60;
  if (mins < 60) return rem > 0 ? `${mins} mnt ${rem} dtk` : `${mins} mnt`;
  const hrs = Math.floor(mins / 60);
  const remMins = mins % 60;
  return `${hrs} jam ${remMins} mnt`;
}

export function DailyReportPage({ storeStatus, onToast }: DailyReportPageProps) {
  const [tab, setTab] = useState<ReportTab>('daily');

  // === Daily Report State ===
  const [date, setDate] = useState(todayLocalDate);
  const [dailySubTab, setDailySubTab] = useState<DailySubTab>('summary');
  const [dailyMenuSearch, setDailyMenuSearch] = useState('');
  const [dailyStockSearch, setDailyStockSearch] = useState('');
  const [onlyVarianceStocks, setOnlyVarianceStocks] = useState(false);
  const [report, setReport] = useState<DailyReportResponse | null>(null);
  const [dailyOrders, setDailyOrders] = useState<OrderDetail[]>([]);
  const [drilldown, setDrilldown] = useState<DrilldownTarget | null>(null);
  const [movements, setMovements] = useState<StockMovement[]>([]);
  const [movementsTotal, setMovementsTotal] = useState(0);
  const [movementsTotalPages, setMovementsTotalPages] = useState(1);
  const [movementsPage, setMovementsPage] = useState(1);
  const [movementType, setMovementType] = useState('');
  const [movementQuery, setMovementQuery] = useState('');
  const [loadingMovements, setLoadingMovements] = useState(false);
  const [showMovements, setShowMovements] = useState(false);
  const [drafts, setDrafts] = useState<Record<number, PhysicalDraft>>({});
  const [dirty, setDirty] = useState(false);
  const [loadingDaily, setLoadingDaily] = useState(true);
  const [savingOpname, setSavingOpname] = useState(false);
  const [opnameError, setOpnameError] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [emailStatus, setEmailStatus] = useState<DailyEmailStatusResponse | null>(null);
  const [sendingEmail, setSendingEmail] = useState(false);
  const dailyReqSeq = useRef(0);

  // === Performance Analytics State ===
  const [analyticsSubTab, setAnalyticsSubTab] = useState<AnalyticsSubTab>('finance');
  const [preset, setPreset] = useState<AnalyticsPreset>('7d');
  const [customFrom, setCustomFrom] = useState(todayLocalDate);
  const [customTo, setCustomTo] = useState(todayLocalDate);
  const [analytics, setAnalytics] = useState<PerformanceAnalyticsResponse | null>(null);
  const [loadingAnalytics, setLoadingAnalytics] = useState(false);
  const analyticsReqSeq = useRef(0);

  const confirmDiscardDirty = useCallback(() => {
    if (!dirty) return true;
    return window.confirm('Ada perubahan opname stok yang belum disimpan. Buang perubahan?');
  }, [dirty]);

  const handleTabChange = (nextTab: ReportTab) => {
    if (nextTab === tab) return;
    if (tab === 'daily' && !confirmDiscardDirty()) return;
    setDrilldown(null);
    setError(null);
    setTab(nextTab);
  };

  const handleDateChange = (nextDate: string) => {
    if (!nextDate || nextDate === date) return;
    if (!confirmDiscardDirty()) return;
    setDrilldown(null);
    setMovementsPage(1);
    setDate(nextDate);
  };

  const loadDaily = useCallback(async () => {
    const seq = ++dailyReqSeq.current;
    try {
      setLoadingDaily(true);
      setError(null);
      setOpnameError(null);
      const [rep, orders] = await Promise.all([
        api.getDailyReport(date),
        api.listOrders(date),
      ]);
      if (seq !== dailyReqSeq.current) return;
      setReport(rep);
      setDailyOrders(orders);
      setDrafts(buildDraftsFromReport(rep));
      setDirty(false);
    } catch (err) {
      if (seq !== dailyReqSeq.current) return;
      setError(err instanceof Error ? err.message : 'Gagal memuat laporan harian');
    } finally {
      if (seq === dailyReqSeq.current) {
        setLoadingDaily(false);
      }
    }
  }, [date]);

  useEffect(() => {
    if (tab !== 'daily') return;
    const ctrl = new AbortController();
    const timer = window.setTimeout(async () => {
      try {
        setLoadingMovements(true);
        const res = await api.listStockMovements(
          date,
          {
            movementType: movementType || undefined,
            q: movementQuery || undefined,
            page: movementsPage,
            limit: 20,
          },
          ctrl.signal
        );
        setMovements(res.items);
        setMovementsTotal(res.total);
        setMovementsTotalPages(res.total_pages);
      } catch (err) {
        if (err instanceof DOMException && err.name === 'AbortError') return;
      } finally {
        if (!ctrl.signal.aborted) setLoadingMovements(false);
      }
    }, movementQuery ? 250 : 0);

    return () => {
      window.clearTimeout(timer);
      ctrl.abort();
    };
  }, [tab, date, movementType, movementQuery, movementsPage]);

  const loadEmailStatus = useCallback(async () => {
    try {
      const status = await api.getDailyEmailStatus();
      setEmailStatus(status);
    } catch {
      setEmailStatus(null);
    }
  }, []);

  useEffect(() => {
    void loadEmailStatus();
  }, [loadEmailStatus]);

  const handleSendDailyEmail = async () => {
    if (!emailStatus?.can_send || sendingEmail) return;
    if (
      report?.store_status === 'OPEN' &&
      !window.confirm(
        'Toko pada tanggal ini masih berstatus BUKA. Tetap kirim laporan sementara melalui email sekarang?'
      )
    ) {
      return;
    }
    try {
      setSendingEmail(true);
      const res = await api.sendDailyReportEmail(date);
      onToast('Email Laporan Terkirim', res.message, 'success');
      void loadEmailStatus();
    } catch (err) {
      onToast(
        'Gagal Mengirim Email',
        err instanceof Error ? err.message : 'Terjadi kesalahan saat mengirim email laporan.',
        'error'
      );
    } finally {
      setSendingEmail(false);
    }
  };

  const loadAnalytics = useCallback(async () => {
    const seq = ++analyticsReqSeq.current;
    try {
      setLoadingAnalytics(true);
      setError(null);
      const data = await api.getPerformanceAnalytics(
        preset,
        preset === 'custom' ? customFrom : undefined,
        preset === 'custom' ? customTo : undefined
      );
      if (seq !== analyticsReqSeq.current) return;
      setAnalytics(data);
    } catch (err) {
      if (seq !== analyticsReqSeq.current) return;
      setError(err instanceof Error ? err.message : 'Gagal memuat analitik performa');
    } finally {
      if (seq === analyticsReqSeq.current) {
        setLoadingAnalytics(false);
      }
    }
  }, [preset, customFrom, customTo]);

  useEffect(() => {
    if (tab === 'daily') {
      void loadDaily();
    } else {
      void loadAnalytics();
    }
  }, [tab, loadDaily, loadAnalytics, storeStatus?.status]);

  const isDayClosed = report?.store_status === 'CLOSED';

  const stockVarianceIds = new Set<number>();
  if (report) {
    for (const row of report.stock_reconciliation) {
      const raw = drafts[row.stock_item_id]?.physical ?? '';
      const parsed = parseNonNegativeInt(raw);
      if (parsed !== null && parsed !== row.system_remaining) {
        stockVarianceIds.add(row.stock_item_id);
      }
    }
  }
  const stockVarianceCount = stockVarianceIds.size;

  const filteredDailyStocks = report
    ? report.stock_reconciliation.filter((row) => {
        if (onlyVarianceStocks && !stockVarianceIds.has(row.stock_item_id)) return false;
        const q = dailyStockSearch.trim().toLowerCase();
        if (q && !row.stock_name.toLowerCase().includes(q) && !row.unit.toLowerCase().includes(q)) {
          return false;
        }
        return true;
      })
    : [];

  const filteredDailyMenus = report
    ? report.sales_by_menu.filter((m) => {
        const q = dailyMenuSearch.trim().toLowerCase();
        if (q && !m.menu_name.toLowerCase().includes(q)) return false;
        return true;
      })
    : [];

  const handleResetOpname = () => {
    if (!report) return;
    setDrafts(buildDraftsFromReport(report));
    setDirty(false);
    setOpnameError(null);
  };

  const handleSavePhysicalStock = async () => {
    if (!report) return;
    const invalidRow = report.stock_reconciliation.find((row) => {
      const raw = drafts[row.stock_item_id]?.physical.trim() ?? '';
      return raw !== '' && parseNonNegativeInt(raw) === null;
    });
    if (invalidRow) {
      const msg = `Stok fisik untuk "${invalidRow.stock_name}" harus berupa angka bulat 0 atau lebih.`;
      setOpnameError(msg);
      onToast('Input opname tidak valid', msg, 'error');
      return;
    }

    try {
      setSavingOpname(true);
      setOpnameError(null);
      setError(null);
      const entries = report.stock_reconciliation.map((row) => {
        const draft = drafts[row.stock_item_id];
        const raw = draft?.physical.trim() ?? '';
        return {
          stock_item_id: row.stock_item_id,
          physical_stock: raw === '' ? null : parseNonNegativeInt(raw),
          notes: draft?.notes ?? '',
        };
      });
      const updated = await api.updatePhysicalStock(date, entries);
      setReport(updated);
      setDrafts(buildDraftsFromReport(updated));
      setDirty(false);
      onToast('Opname stok fisik disimpan', undefined, 'success');
    } catch (err) {
      const msg = err instanceof Error ? err.message : 'Gagal menyimpan opname stok';
      setOpnameError(msg);
      onToast('Gagal menyimpan opname', msg, 'error');
    } finally {
      setSavingOpname(false);
    }
  };

  const movementLabel = (t: StockMovement['movement_type']) => {
    switch (t) {
      case 'SET_INITIAL':
        return 'Stok Awal';
      case 'RESTOCK':
        return 'Restock';
      case 'ORDER_DEDUCT':
        return 'Terpakai';
      case 'ORDER_VOID_RESTORE':
        return 'Batal (Void)';
      case 'CLOSE_RESET':
        return 'Reset Tutup';
    }
  };

  const maxTrendRev = Math.max(
    1,
    ...(analytics?.daily_trend.map((d) => Math.max(d.revenue, d.expenses)) ?? [1])
  );
  const maxPeakOrders = Math.max(1, ...(analytics?.peak_hours.map((p) => p.order_count) ?? [1]));
  const maxWeekdayRev = Math.max(1, ...(analytics?.by_weekday.map((w) => w.revenue) ?? [1]));

  return (
    <div className="space-y-4">
      {/* Top Switcher */}
      <div className="flex flex-col gap-2.5 lg:flex-row lg:items-center lg:justify-between">
        <div
          role="tablist"
          aria-label="Jenis laporan"
          className="grid grid-cols-2 rounded-xl border border-brand-amber-soft bg-white p-1 sm:inline-flex"
        >
          <button
            type="button"
            role="tab"
            aria-selected={tab === 'daily'}
            onClick={() => handleTabChange('daily')}
            className={`inline-flex min-h-[40px] items-center justify-center gap-1.5 rounded-lg px-3.5 text-xs font-bold transition sm:min-h-[36px] ${
              tab === 'daily'
                ? 'bg-brand-orange-dark text-white'
                : 'text-brand-brown/80 hover:bg-brand-cream'
            }`}
          >
            <TrendingUp className="h-3.5 w-3.5" />
            <span>Laporan Harian</span>
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={tab === 'analytics'}
            onClick={() => handleTabChange('analytics')}
            className={`inline-flex min-h-[40px] items-center justify-center gap-1.5 rounded-lg px-3.5 text-xs font-bold transition sm:min-h-[36px] ${
              tab === 'analytics'
                ? 'bg-brand-orange-dark text-white'
                : 'text-brand-brown/80 hover:bg-brand-cream'
            }`}
          >
            <BarChart3 className="h-3.5 w-3.5" />
            <span>Analitik Performa</span>
          </button>
        </div>

        {tab === 'daily' && (
          <div className="flex flex-col gap-2 sm:flex-row sm:flex-wrap sm:items-center">
            <div className="flex items-center gap-2">
              <div className="inline-flex flex-1 items-center justify-between rounded-xl border border-brand-amber bg-white p-0.5 sm:flex-initial">
                <button
                  type="button"
                  aria-label="Hari sebelumnya"
                  title="Hari sebelumnya"
                  onClick={() => handleDateChange(shiftLocalDate(date, -1))}
                  className="inline-flex h-9 w-9 items-center justify-center rounded-lg text-brand-brown transition hover:bg-brand-cream-deep focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange"
                >
                  <ChevronLeft className="h-4 w-4" />
                </button>
                <input
                  type="date"
                  aria-label="Tanggal laporan harian"
                  value={date}
                  onChange={(e) => handleDateChange(e.target.value)}
                  className="h-9 bg-transparent px-2 text-xs font-bold tabular-nums text-brand-brown focus:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange"
                />
                <button
                  type="button"
                  aria-label="Hari berikutnya"
                  title="Hari berikutnya"
                  disabled={date >= todayLocalDate()}
                  onClick={() => handleDateChange(shiftLocalDate(date, 1))}
                  className="inline-flex h-9 w-9 items-center justify-center rounded-lg text-brand-brown transition hover:bg-brand-cream-deep focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange disabled:cursor-not-allowed disabled:opacity-35"
                >
                  <ChevronRight className="h-4 w-4" />
                </button>
              </div>
              {date !== todayLocalDate() && (
                <button
                  type="button"
                  onClick={() => handleDateChange(todayLocalDate())}
                  className="inline-flex h-10 shrink-0 items-center rounded-xl border border-brand-amber bg-brand-cream px-3 text-xs font-bold text-brand-brown hover:bg-brand-cream-deep focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange"
                >
                  Hari Ini
                </button>
              )}
              <button
                type="button"
                aria-label="Muat ulang laporan harian"
                title="Muat ulang"
                onClick={() => {
                  if (!confirmDiscardDirty()) return;
                  setDrilldown(null);
                  void loadDaily();
                }}
                className="inline-flex h-10 w-10 shrink-0 items-center justify-center rounded-xl border border-brand-amber bg-white text-xs font-bold text-brand-brown hover:bg-brand-cream-deep focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange"
              >
                <RefreshCw className={`h-4 w-4 ${loadingDaily ? 'animate-spin' : ''}`} />
              </button>
            </div>

            <div className="grid grid-cols-2 gap-2 sm:flex sm:items-center">
              <a
                href={api.getCsvExportUrl(date)}
                download={`laporan-${date}.csv`}
                className="inline-flex h-10 items-center justify-center gap-1.5 rounded-xl bg-brand-brown px-3.5 text-xs font-bold text-brand-cream hover:bg-brand-brown-dark focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange"
              >
                <Download className="h-4 w-4" />
                <span>Export CSV</span>
              </a>
              <button
                type="button"
                onClick={() => void handleSendDailyEmail()}
                disabled={!emailStatus?.can_send || sendingEmail}
                title={
                  emailStatus?.reason ??
                  'Kirim laporan PDF & analisa harian tanggal ini ke email penerima'
                }
                className="inline-flex h-10 items-center justify-center gap-1.5 rounded-xl bg-brand-orange px-3.5 text-xs font-bold text-white shadow-sm transition hover:bg-brand-orange-dark focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange disabled:cursor-not-allowed disabled:opacity-45"
              >
                <Mail className="h-4 w-4" />
                <span>{sendingEmail ? 'Mengirim...' : 'Kirim Email'}</span>
              </button>
            </div>
          </div>
        )}
      </div>

      {error && (
        <div
          role="alert"
          className="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-rose-200 bg-rose-50 px-4 py-3 text-sm font-medium text-rose-700"
        >
          <span>{error}</span>
          <button
            type="button"
            onClick={() => void (tab === 'daily' ? loadDaily() : loadAnalytics())}
            className="inline-flex h-8 items-center gap-1 rounded-lg border border-rose-300 bg-white px-2.5 text-xs font-bold text-rose-700 hover:bg-rose-100"
          >
            <RefreshCw className="h-3.5 w-3.5" />
            <span>Coba Lagi</span>
          </button>
        </div>
      )}

      {/* ==================== TAB 1: DAILY REPORT ==================== */}
      {tab === 'daily' &&
        (loadingDaily && !report ? (
          <div className="rounded-2xl border border-brand-amber-soft bg-white p-10 text-center text-sm text-brand-brown/75">
            Memuat laporan harian...
          </div>
        ) : !report ? (
          <div className="rounded-2xl border border-rose-200 bg-white p-8 text-center">
            <p className="text-sm font-bold text-brand-brown">
              Laporan harian untuk tanggal {date} gagal dimuat.
            </p>
            <button
              type="button"
              onClick={() => void loadDaily()}
              className="mt-3 inline-flex h-10 items-center gap-1.5 rounded-xl bg-brand-orange-dark px-4 text-xs font-bold text-white hover:bg-brand-brown"
            >
              <RefreshCw className="h-4 w-4" />
              <span>Muat Ulang</span>
            </button>
          </div>
        ) : (
          <div className="space-y-4">
            {/* Revenue, Expenses & Net Profit KPI Cards (Compact Balanced 2x3 Mobile -> 3x2 Tablet -> 6 Desktop) */}
            <div className="grid grid-cols-2 gap-2.5 sm:grid-cols-3 sm:gap-3 lg:grid-cols-6">
              <button
                type="button"
                onClick={() => {
                  const paidOrders = dailyOrders.filter((o) => o.status === 'PAID');
                  setDrilldown({
                    kind: 'orders',
                    title: 'Detail Pendapatan Lunas',
                    subtitle: `${report.business_date} • ${paidOrders.length} nota • ${formatRupiah(report.revenue.paid_total)}`,
                    orders: paidOrders,
                    emptyText: 'Belum ada nota lunas pada tanggal ini.',
                  });
                }}
                className="group rounded-2xl border border-emerald-200 bg-white p-3 text-left shadow-sm transition hover:border-emerald-400 hover:shadow-md active:scale-[0.99] sm:p-4"
              >
                <div className="flex items-center justify-between gap-1">
                  <p className="text-[11px] font-semibold text-brand-brown/75 sm:text-xs">Pendapatan Lunas</p>
                  <ChevronRight className="h-3.5 w-3.5 shrink-0 text-emerald-600/60 transition group-hover:translate-x-0.5" />
                </div>
                <p className="mt-1 text-base font-extrabold tabular-nums text-emerald-700 sm:text-lg">
                  {formatRupiah(report.revenue.paid_total)}
                </p>
                <p className="mt-0.5 text-[11px] tabular-nums text-brand-brown/65">
                  {report.revenue.paid_count} nota • {report.revenue.total_portions_sold} porsi
                </p>
              </button>

              <button
                type="button"
                onClick={() =>
                  setDrilldown({
                    kind: 'expenses',
                    title: 'Detail Pengeluaran Harian',
                    subtitle: `${report.business_date} • ${report.expenses.length} catatan • ${formatRupiah(report.revenue.total_expenses)}`,
                    expenses: report.expenses,
                  })
                }
                className="group rounded-2xl border border-rose-200 bg-white p-3 text-left shadow-sm transition hover:border-rose-400 hover:shadow-md active:scale-[0.99] sm:p-4"
              >
                <div className="flex items-center justify-between gap-1">
                  <p className="text-[11px] font-semibold text-brand-brown/75 sm:text-xs">Pengeluaran Harian</p>
                  <ChevronRight className="h-3.5 w-3.5 shrink-0 text-rose-600/60 transition group-hover:translate-x-0.5" />
                </div>
                <p className="mt-1 text-base font-extrabold tabular-nums text-rose-700 sm:text-lg">
                  {formatRupiah(report.revenue.total_expenses)}
                </p>
                <p className="mt-0.5 text-[11px] tabular-nums text-brand-brown/65">
                  {report.expenses.length} catatan biaya
                </p>
              </button>

              <button
                type="button"
                onClick={() => {
                  const paidOrders = dailyOrders.filter((o) => o.status === 'PAID');
                  setDrilldown({
                    kind: 'net_profit',
                    title: 'Detail Arus Kas Bersih',
                    subtitle: `${report.business_date} • Lunas ${formatRupiah(report.revenue.paid_total)} − Biaya ${formatRupiah(report.revenue.total_expenses)}`,
                    paidTotal: report.revenue.paid_total,
                    expensesTotal: report.revenue.total_expenses,
                    netProfit: report.revenue.net_profit,
                    orders: paidOrders,
                    expenses: report.expenses,
                  });
                }}
                className="group rounded-2xl border border-brand-orange/40 bg-brand-cream-deep/60 p-3 text-left shadow-sm transition hover:border-brand-orange hover:shadow-md active:scale-[0.99] sm:p-4"
              >
                <div className="flex items-center justify-between gap-1">
                  <p className="text-[11px] font-bold text-brand-brown sm:text-xs">Arus Kas Bersih</p>
                  <ChevronRight className="h-3.5 w-3.5 shrink-0 text-brand-brown/60 transition group-hover:translate-x-0.5" />
                </div>
                <p
                  className={`mt-1 text-base font-extrabold tabular-nums sm:text-lg ${
                    report.revenue.net_profit >= 0 ? 'text-brand-brown' : 'text-rose-700'
                  }`}
                >
                  {formatRupiah(report.revenue.net_profit)}
                </p>
                <p className="mt-0.5 text-[11px] tabular-nums text-brand-brown/70">
                  Lunas − Biaya
                  {report.revenue.total_discounts > 0
                    ? ` • Diskon ${formatRupiah(report.revenue.total_discounts)}`
                    : ''}
                </p>
              </button>

              <div className="rounded-2xl border border-emerald-200 bg-emerald-50/40 p-3 shadow-sm sm:p-4">
                <p className="text-[11px] font-bold text-emerald-900 sm:text-xs">Untung Penjualan</p>
                <p
                  className={`mt-1 text-base font-extrabold tabular-nums sm:text-lg ${
                    report.revenue.sales_profit >= 0 ? 'text-emerald-700' : 'text-rose-700'
                  }`}
                >
                  {formatRupiah(report.revenue.sales_profit)}
                </p>
                <p className="mt-0.5 text-[11px] tabular-nums text-brand-brown/75">
                  Modal {formatRupiah(report.revenue.total_cost)}
                  {report.revenue.paid_total > 0
                    ? ` • Margin ${((report.revenue.sales_profit / report.revenue.paid_total) * 100).toFixed(1)}%`
                    : ''}
                </p>
                {report.revenue.unset_cost_qty > 0 && (
                  <p className="mt-1 text-[10px] font-semibold text-amber-800 sm:text-[11px]">
                    {report.revenue.unset_cost_qty} porsi ({report.revenue.unset_cost_menu_count} menu) belum isi modal
                  </p>
                )}
              </div>

              <button
                type="button"
                onClick={() => {
                  const unpaidOrders = dailyOrders.filter((o) => o.status === 'UNPAID');
                  setDrilldown({
                    kind: 'orders',
                    title: 'Detail Nota Belum Bayar',
                    subtitle: `${report.business_date} • ${unpaidOrders.length} nota • ${formatRupiah(report.revenue.unpaid_total)}`,
                    orders: unpaidOrders,
                    emptyText: 'Tidak ada nota belum bayar pada tanggal ini.',
                  });
                }}
                className="group rounded-2xl border border-brand-amber-soft bg-white p-3 text-left shadow-sm transition hover:border-amber-400 hover:shadow-md active:scale-[0.99] sm:p-4"
              >
                <div className="flex items-center justify-between gap-1">
                  <p className="text-[11px] font-semibold text-brand-brown/75 sm:text-xs">Belum Bayar</p>
                  <ChevronRight className="h-3.5 w-3.5 shrink-0 text-amber-600/60 transition group-hover:translate-x-0.5" />
                </div>
                <p className="mt-1 text-base font-extrabold tabular-nums text-amber-700 sm:text-lg">
                  {formatRupiah(report.revenue.unpaid_total)}
                </p>
                <p className="mt-0.5 text-[11px] tabular-nums text-brand-brown/65">
                  {report.revenue.unpaid_count} nota
                </p>
              </button>

              <button
                type="button"
                onClick={() => {
                  const voidedOrders = dailyOrders.filter((o) => o.status === 'VOIDED');
                  setDrilldown({
                    kind: 'orders',
                    title: 'Detail Nota Dibatalkan (Void)',
                    subtitle: `${report.business_date} • ${voidedOrders.length} nota • ${formatRupiah(report.revenue.voided_total)}`,
                    orders: voidedOrders,
                    emptyText: 'Tidak ada nota dibatalkan pada tanggal ini.',
                  });
                }}
                className="group rounded-2xl border border-brand-amber-soft bg-white p-3 text-left shadow-sm transition hover:border-stone-400 hover:shadow-md active:scale-[0.99] sm:p-4"
              >
                <div className="flex items-center justify-between gap-1">
                  <p className="text-[11px] font-semibold text-brand-brown/75 sm:text-xs">Dibatalkan</p>
                  <ChevronRight className="h-3.5 w-3.5 shrink-0 text-stone-500/70 transition group-hover:translate-x-0.5" />
                </div>
                <p className="mt-1 text-base font-extrabold tabular-nums text-stone-600 sm:text-lg">
                  {formatRupiah(report.revenue.voided_total)}
                </p>
                <p className="mt-0.5 text-[11px] tabular-nums text-brand-brown/65">
                  {report.revenue.voided_count} nota
                </p>
              </button>
            </div>

            {/* Sticky Daily Sub-Tab Switcher */}
            <div className="sticky top-0 z-20 -mx-1 bg-brand-cream/95 px-1 py-1.5 backdrop-blur-sm">
              <div
                role="tablist"
                aria-label="Bagian laporan harian"
                className="grid grid-cols-3 gap-1 rounded-xl border border-brand-amber-soft bg-white p-1 shadow-sm"
              >
                <button
                  type="button"
                  role="tab"
                  aria-selected={dailySubTab === 'summary'}
                  onClick={() => setDailySubTab('summary')}
                  className={`inline-flex min-h-[44px] items-center justify-center rounded-lg px-2 text-xs font-bold transition focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange sm:min-h-[38px] ${
                    dailySubTab === 'summary'
                      ? 'bg-brand-orange-dark text-white'
                      : 'text-brand-brown/80 hover:bg-brand-cream'
                  }`}
                >
                  Bayar &amp; Channel
                </button>
                <button
                  type="button"
                  role="tab"
                  aria-selected={dailySubTab === 'menu'}
                  onClick={() => setDailySubTab('menu')}
                  className={`inline-flex min-h-[44px] items-center justify-center gap-1.5 rounded-lg px-2 text-xs font-bold transition focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange sm:min-h-[38px] ${
                    dailySubTab === 'menu'
                      ? 'bg-brand-orange-dark text-white'
                      : 'text-brand-brown/80 hover:bg-brand-cream'
                  }`}
                >
                  <span>Menu</span>
                  <span
                    className={`rounded-full px-1.5 py-0.5 text-[10px] font-extrabold tabular-nums ${
                      dailySubTab === 'menu'
                        ? 'bg-white/20 text-white'
                        : 'bg-brand-cream-deep text-brand-brown'
                    }`}
                  >
                    {report.sales_by_menu.length}
                  </span>
                </button>
                <button
                  type="button"
                  role="tab"
                  aria-selected={dailySubTab === 'stock'}
                  onClick={() => setDailySubTab('stock')}
                  className={`inline-flex min-h-[44px] items-center justify-center gap-1.5 rounded-lg px-2 text-xs font-bold transition focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange sm:min-h-[38px] ${
                    dailySubTab === 'stock'
                      ? 'bg-brand-orange-dark text-white'
                      : 'text-brand-brown/80 hover:bg-brand-cream'
                  }`}
                >
                  <span>Stok</span>
                  <span
                    className={`rounded-full px-1.5 py-0.5 text-[10px] font-extrabold tabular-nums ${
                      dailySubTab === 'stock'
                        ? 'bg-white/20 text-white'
                        : stockVarianceCount > 0
                          ? 'bg-amber-100 text-amber-800'
                          : 'bg-brand-cream-deep text-brand-brown'
                    }`}
                  >
                    {report.stock_reconciliation.length}
                  </span>
                  {dirty && (
                    <span
                      className="h-2 w-2 rounded-full bg-amber-400"
                      title="Ada perubahan opname belum disimpan"
                    />
                  )}
                </button>
              </div>
            </div>

            {dailySubTab === 'summary' && (
              <div className="space-y-4">
            {/* Payment Method Breakdown (Cash Drawer vs QRIS vs Delivery/Other) */}
            <div className="rounded-2xl border border-brand-amber-soft bg-white p-4 shadow-sm">
              <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
                <div>
                  <h3 className="text-sm font-bold text-brand-brown">
                    Rincian Metode Pembayaran (Lunas)
                  </h3>
                  <p className="text-[11px] text-brand-brown/65">
                    Pisahkan uang laci kasir (Tunai) dan pembayaran non-tunai (QRIS / Platform)
                  </p>
                </div>
                <span className="rounded-full bg-emerald-50 px-2.5 py-1 text-xs font-extrabold text-emerald-800 tabular-nums">
                  Total Lunas: {formatRupiah(report.revenue.paid_total)}
                </span>
              </div>
              <div
                className={`grid grid-cols-1 gap-3 ${
                  report.revenue.other_paid_count > 0 ? 'sm:grid-cols-3' : 'sm:grid-cols-2'
                }`}
              >
                <button
                  type="button"
                  onClick={() => {
                    const cashOrders = dailyOrders.filter(
                      (o) => o.status === 'PAID' && o.payment_method === 'CASH'
                    );
                    setDrilldown({
                      kind: 'orders',
                      title: 'Detail Pembayaran Tunai (Laci Kasir)',
                      subtitle: `${report.business_date} • ${report.revenue.cash_count} nota • ${formatRupiah(report.revenue.cash_total)}`,
                      orders: cashOrders,
                      emptyText: 'Belum ada nota lunas Tunai pada tanggal ini.',
                    });
                  }}
                  className="group rounded-xl border border-emerald-200 bg-emerald-50/40 p-3.5 text-left transition hover:border-emerald-400 hover:shadow-sm"
                >
                  <div className="flex items-center justify-between gap-1">
                    <span className="inline-flex items-center gap-1.5 text-xs font-bold text-emerald-900">
                      <Banknote className="h-4 w-4 text-emerald-700" />
                      <span>Tunai (Laci Kasir)</span>
                    </span>
                    <ChevronRight className="h-3.5 w-3.5 text-emerald-700/60 transition group-hover:translate-x-0.5" />
                  </div>
                  <p className="mt-1.5 text-lg font-extrabold text-emerald-800 tabular-nums">
                    {formatRupiah(report.revenue.cash_total)}
                  </p>
                  <p className="mt-0.5 text-[11px] text-emerald-900/75">
                    {report.revenue.cash_count} nota tunai
                  </p>
                </button>

                <button
                  type="button"
                  onClick={() => {
                    const qrisOrders = dailyOrders.filter(
                      (o) => o.status === 'PAID' && o.payment_method === 'QRIS'
                    );
                    setDrilldown({
                      kind: 'orders',
                      title: 'Detail Pembayaran QRIS',
                      subtitle: `${report.business_date} • ${report.revenue.qris_count} nota • ${formatRupiah(report.revenue.qris_total)}`,
                      orders: qrisOrders,
                      emptyText: 'Belum ada nota lunas QRIS pada tanggal ini.',
                    });
                  }}
                  className="group rounded-xl border border-sky-200 bg-sky-50/40 p-3.5 text-left transition hover:border-sky-400 hover:shadow-sm"
                >
                  <div className="flex items-center justify-between gap-1">
                    <span className="inline-flex items-center gap-1.5 text-xs font-bold text-sky-900">
                      <QrCode className="h-4 w-4 text-sky-700" />
                      <span>QRIS</span>
                    </span>
                    <ChevronRight className="h-3.5 w-3.5 text-sky-700/60 transition group-hover:translate-x-0.5" />
                  </div>
                  <p className="mt-1.5 text-lg font-extrabold text-sky-800 tabular-nums">
                    {formatRupiah(report.revenue.qris_total)}
                  </p>
                  <p className="mt-0.5 text-[11px] text-sky-900/75">
                    {report.revenue.qris_count} nota QRIS
                  </p>
                </button>

                {report.revenue.other_paid_count > 0 && (
                  <button
                    type="button"
                    onClick={() => {
                      const otherOrders = dailyOrders.filter(
                        (o) => o.status === 'PAID' && !o.payment_method
                      );
                      setDrilldown({
                        kind: 'orders',
                        title: 'Detail Platform / Lainnya',
                        subtitle: `${report.business_date} • ${report.revenue.other_paid_count} nota • ${formatRupiah(report.revenue.other_paid_total)}`,
                        orders: otherOrders,
                        emptyText: 'Tidak ada nota platform/lainnya pada tanggal ini.',
                      });
                    }}
                    className="group rounded-xl border border-brand-amber-soft bg-brand-cream/50 p-3.5 text-left transition hover:border-brand-orange hover:shadow-sm"
                  >
                    <div className="flex items-center justify-between gap-1">
                      <span className="text-xs font-bold text-brand-brown">
                        Platform / Lainnya
                      </span>
                      <ChevronRight className="h-3.5 w-3.5 text-brand-brown/60 transition group-hover:translate-x-0.5" />
                    </div>
                    <p className="mt-1.5 text-lg font-extrabold text-brand-brown tabular-nums">
                      {formatRupiah(report.revenue.other_paid_total)}
                    </p>
                    <p className="mt-0.5 text-[11px] text-brand-brown/70">
                      {report.revenue.other_paid_count} nota (GoFood/Grab/dll)
                    </p>
                  </button>
                )}
              </div>
            </div>

            {/* Promo & Voucher Usage Summary */}
            {(report.revenue.total_discounts > 0 ||
              report.promo_summary.length > 0 ||
              report.voucher_summary.length > 0) && (
              <div className="rounded-2xl border border-emerald-200 bg-white p-4 shadow-sm">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div>
                    <h3 className="text-sm font-extrabold text-brand-brown">
                      Rekap Promo &amp; Voucher ({report.business_date})
                    </h3>
                    <p className="text-[11px] text-brand-brown/65">
                      Klik untuk lihat daftar nota yang mendapat potongan
                    </p>
                  </div>
                  <button
                    type="button"
                    onClick={() => {
                      const discounted = dailyOrders.filter(
                        (o) => o.status === 'PAID' && o.discount_amount > 0
                      );
                      setDrilldown({
                        kind: 'orders',
                        title: 'Daftar Nota Dapat Diskon',
                        subtitle: `${report.business_date} • ${discounted.length} nota • Total potongan ${formatRupiah(report.revenue.total_discounts)}`,
                        orders: discounted,
                        emptyText: 'Tidak ada nota lunas yang mendapat diskon pada tanggal ini.',
                      });
                    }}
                    className="inline-flex min-h-[36px] items-center gap-1 rounded-full bg-emerald-100 px-3 py-1.5 text-xs font-extrabold text-emerald-800 transition hover:bg-emerald-200 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange"
                  >
                    <span>
                      Total -{formatRupiah(report.revenue.total_discounts)} ({report.revenue.discounted_orders} nota)
                    </span>
                    <ChevronRight className="h-3.5 w-3.5" />
                  </button>
                </div>

                <div className="mt-3 grid grid-cols-1 gap-3 lg:grid-cols-2">
                  {/* Promo Instan */}
                  <div className="rounded-xl border border-emerald-100 bg-emerald-50/30 p-3">
                    <p className="mb-2 text-xs font-extrabold text-brand-brown">Promo Instan</p>
                    {report.promo_summary.length === 0 ? (
                      <p className="text-xs text-brand-brown/75">Tidak ada promo dipakai hari ini.</p>
                    ) : (
                      <div className="space-y-2">
                        {report.promo_summary.map((pm) => (
                          <button
                            key={pm.promo_name}
                            type="button"
                            onClick={() => {
                              const matched = dailyOrders.filter(
                                (o) =>
                                  o.status === 'PAID' &&
                                  o.applied_promotions.some(
                                    (ap) =>
                                      ap.status === 'APPLIED' &&
                                      ap.promo_name_snapshot === pm.promo_name
                                  )
                              );
                              setDrilldown({
                                kind: 'orders',
                                title: `Nota Promo: ${pm.promo_name}`,
                                subtitle: `${report.business_date} • ${pm.order_count} nota lunas • -${formatRupiah(pm.total_discount)}`,
                                orders: matched,
                                emptyText: 'Tidak ada nota lunas untuk promo ini.',
                              });
                            }}
                            className="flex min-h-[44px] w-full items-center justify-between rounded-xl border border-emerald-200/80 bg-white px-3 py-2.5 text-left text-xs transition hover:border-emerald-400 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange"
                          >
                            <div>
                              <p className="font-bold text-brand-brown">{pm.promo_name}</p>
                              <p className="text-[11px] text-brand-brown/65">
                                {pm.order_count} nota lunas
                              </p>
                            </div>
                            <span className="inline-flex items-center gap-1 font-extrabold text-emerald-700 tabular-nums">
                              -{formatRupiah(pm.total_discount)}
                              <ChevronRight className="h-3.5 w-3.5 text-emerald-600/70" />
                            </span>
                          </button>
                        ))}
                      </div>
                    )}
                  </div>

                  {/* Voucher */}
                  <div className="rounded-xl border border-sky-100 bg-sky-50/30 p-3">
                    <p className="mb-2 text-xs font-extrabold text-brand-brown">Voucher</p>
                    {report.voucher_summary.length === 0 ? (
                      <p className="text-xs text-brand-brown/75">Tidak ada voucher ditukar hari ini.</p>
                    ) : (
                      <div className="space-y-2">
                        {report.voucher_summary.map((vc) => (
                          <button
                            key={vc.campaign_name}
                            type="button"
                            onClick={() => {
                              const matched = dailyOrders.filter(
                                (o) =>
                                  o.status === 'PAID' &&
                                  o.applied_vouchers.some(
                                    (av) =>
                                      av.status === 'APPLIED' &&
                                      av.campaign_name_snapshot === vc.campaign_name
                                  )
                              );
                              setDrilldown({
                                kind: 'orders',
                                title: `Nota Voucher: ${vc.campaign_name}`,
                                subtitle: `${report.business_date} • ${vc.order_count} nota lunas • -${formatRupiah(vc.total_discount)}`,
                                orders: matched,
                                emptyText: 'Tidak ada nota lunas untuk voucher ini.',
                              });
                            }}
                            className="flex min-h-[44px] w-full items-center justify-between rounded-xl border border-sky-200/80 bg-white px-3 py-2.5 text-left text-xs transition hover:border-sky-400 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange"
                          >
                            <div>
                              <p className="font-bold text-brand-brown">{vc.campaign_name}</p>
                              <p className="text-[11px] text-brand-brown/65">
                                {vc.order_count} nota lunas
                              </p>
                            </div>
                            <span className="inline-flex items-center gap-1 font-extrabold text-sky-700 tabular-nums">
                              -{formatRupiah(vc.total_discount)}
                              <ChevronRight className="h-3.5 w-3.5 text-sky-600/70" />
                            </span>
                          </button>
                        ))}
                      </div>
                    )}
                  </div>
                </div>
              </div>
            )}

            {/* Sales Grouped by Channel */}
            <div className="rounded-2xl border border-brand-amber-soft bg-white p-4 shadow-sm">
              <div className="flex items-center justify-between gap-2">
                <h3 className="text-sm font-extrabold text-brand-brown">
                  Total Penjualan per Channel ({report.business_date})
                </h3>
                <span className="text-[11px] text-brand-brown/55">Klik untuk lihat transaksi</span>
              </div>
              {report.sales_by_channel.length === 0 ? (
                <p className="mt-2 text-xs text-brand-brown/60">Belum ada penjualan pada tanggal ini.</p>
              ) : (
                <div className="mt-3 grid grid-cols-1 gap-2.5 sm:grid-cols-2 lg:grid-cols-4">
                  {report.sales_by_channel.map((ch) => (
                    <button
                      key={ch.channel_name}
                      type="button"
                      onClick={() => {
                        const channelOrders = dailyOrders.filter(
                          (o) => o.status !== 'VOIDED' && o.channel_name === ch.channel_name
                        );
                        setDrilldown({
                          kind: 'orders',
                          title: `Transaksi Channel ${ch.channel_name}`,
                          subtitle: `${report.business_date} • ${channelOrders.length} nota • ${formatRupiah(ch.total_revenue)}`,
                          orders: channelOrders,
                          emptyText: `Tidak ada transaksi aktif untuk channel ${ch.channel_name}.`,
                        });
                      }}
                      className="group rounded-xl border border-brand-amber-soft bg-brand-cream/60 p-3 text-left transition hover:border-brand-orange hover:bg-brand-cream active:scale-[0.99]"
                    >
                      <div className="flex items-center justify-between">
                        <span className="text-xs font-extrabold text-brand-brown">
                          {ch.channel_name}
                        </span>
                        <span className="inline-flex items-center gap-0.5 rounded-full bg-white px-2 py-0.5 text-[11px] font-bold text-brand-brown/80">
                          {ch.order_count} nota
                          <ChevronRight className="h-3 w-3 text-brand-orange/70 transition group-hover:translate-x-0.5" />
                        </span>
                      </div>
                      <p className="mt-1.5 text-base font-extrabold text-brand-orange">
                        {formatRupiah(ch.total_revenue)}
                      </p>
                      <p className="text-[11px] text-brand-brown/65">
                        Lunas: {formatRupiah(ch.paid_revenue)}
                        {ch.unpaid_count > 0 ? ` • Belum: ${ch.unpaid_count}` : ''}
                      </p>
                    </button>
                  ))}
                </div>
              )}
            </div>
              </div>
            )}

            {dailySubTab === 'stock' && (
              <div className="space-y-4">
            {/* Stock Reconciliation per Stock Item */}
            <div className="rounded-2xl border border-brand-amber-soft bg-white p-4 shadow-sm">
              <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
                <div>
                  <h3 className="text-sm font-extrabold text-brand-brown">
                    Rekonsiliasi Stok Akhir Hari (Per Item Stok)
                  </h3>
                  <p className="text-xs text-brand-brown/75">
                    Stok Awal + Restock − Terpakai = Sisa Sistem
                  </p>
                </div>
                {isDayClosed ? (
                  <span className="inline-flex items-center gap-1.5 rounded-full border border-rose-200 bg-rose-50 px-3 py-1 text-xs font-bold text-rose-700">
                    <Lock className="h-3.5 w-3.5" />
                    <span>Hari ditutup — opname terkunci</span>
                  </span>
                ) : (
                  <div className="flex items-center gap-2">
                    {dirty && (
                      <button
                        type="button"
                        disabled={savingOpname}
                        onClick={handleResetOpname}
                        className="inline-flex h-10 items-center gap-1.5 rounded-xl border border-brand-amber bg-white px-3 text-xs font-bold text-brand-brown hover:bg-brand-cream-deep disabled:opacity-50"
                      >
                        <RotateCcw className="h-3.5 w-3.5" />
                        <span>Batal</span>
                      </button>
                    )}
                    <button
                      type="button"
                      disabled={!dirty || savingOpname}
                      onClick={() => void handleSavePhysicalStock()}
                      className="inline-flex h-10 items-center gap-1.5 rounded-xl bg-brand-orange-dark px-3.5 text-xs font-bold text-white hover:bg-brand-brown disabled:bg-stone-300"
                    >
                      <Save className="h-3.5 w-3.5" />
                      <span>{savingOpname ? 'Menyimpan...' : 'Simpan Opname'}</span>
                    </button>
                  </div>
                )}
              </div>

              {opnameError && (
                <div
                  role="alert"
                  className="mb-3 rounded-xl border border-rose-200 bg-rose-50 px-3.5 py-2.5 text-xs font-semibold text-rose-700"
                >
                  {opnameError}
                </div>
              )}

              {report.stock_reconciliation.length === 0 ? (
                <p className="rounded-xl border border-dashed border-brand-amber-soft py-6 text-center text-xs text-brand-brown/75">
                  Belum ada data stok pada tanggal {report.business_date}.
                </p>
              ) : (
                <>
                  <div className="mb-3 flex flex-col gap-2 sm:flex-row sm:items-center">
                    <div className="relative flex-1">
                      <Search className="pointer-events-none absolute left-3 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-brand-brown/50" />
                      <input
                        type="text"
                        aria-label="Cari item stok opname"
                        value={dailyStockSearch}
                        onChange={(e) => setDailyStockSearch(e.target.value)}
                        placeholder="Cari nama stok atau satuan..."
                        className="h-10 w-full rounded-xl border border-brand-amber-soft bg-brand-cream/30 pl-9 pr-8 text-xs text-brand-brown placeholder:text-brand-brown/50 focus:border-brand-orange focus:bg-white focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange"
                      />
                      {dailyStockSearch && (
                        <button
                          type="button"
                          aria-label="Hapus pencarian stok opname"
                          onClick={() => setDailyStockSearch('')}
                          className="absolute right-2 top-1/2 -translate-y-1/2 rounded-md p-1 text-brand-brown/50 hover:bg-brand-cream hover:text-brand-brown"
                        >
                          <X className="h-3.5 w-3.5" />
                        </button>
                      )}
                    </div>
                    <button
                      type="button"
                      aria-pressed={onlyVarianceStocks}
                      onClick={() => setOnlyVarianceStocks((v) => !v)}
                      className={`inline-flex h-10 shrink-0 items-center justify-center gap-1.5 rounded-xl border px-3 text-xs font-bold tabular-nums transition focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange ${
                        onlyVarianceStocks
                          ? 'border-amber-500 bg-amber-500 text-white'
                          : 'border-brand-amber-soft bg-white text-brand-brown hover:bg-brand-cream'
                      }`}
                    >
                      <span>Hanya ada selisih ({stockVarianceCount})</span>
                    </button>
                  </div>
                  {filteredDailyStocks.length === 0 ? (
                    <div className="rounded-xl border border-dashed border-brand-amber-soft py-6 text-center text-xs text-brand-brown/75">
                      <p>Tidak ada item stok yang cocok dengan filter saat ini.</p>
                      <button
                        type="button"
                        onClick={() => {
                          setDailyStockSearch('');
                          setOnlyVarianceStocks(false);
                        }}
                        className="mt-2 inline-flex h-8 items-center rounded-lg border border-brand-amber-soft bg-white px-3 text-xs font-bold text-brand-brown hover:bg-brand-cream"
                      >
                        Reset Filter
                      </button>
                    </div>
                  ) : (
                    <>
                  {/* Mobile Stacked Opname Cards (< md) */}
                  <div className="space-y-2.5 md:hidden">
                    {filteredDailyStocks.map((row) => {
                      const d = drafts[row.stock_item_id];
                      const raw = d?.physical ?? '';
                      const parsed = parseNonNegativeInt(raw);
                      const invalid = raw.trim() !== '' && parsed === null;
                      const variance = parsed === null ? null : parsed - row.system_remaining;
                      return (
                        <div
                          key={row.stock_item_id}
                          className="rounded-xl border border-brand-amber-soft bg-brand-cream/40 p-3"
                        >
                          <div className="flex items-start justify-between gap-2">
                            <div className="min-w-0">
                              <p className="text-xs font-extrabold text-brand-brown">
                                {row.stock_name}{' '}
                                <span className="font-semibold text-brand-brown/75">({row.unit})</span>
                              </p>
                              <p className="mt-0.5 text-[11px] tabular-nums text-brand-brown/75">
                                Awal {row.initial_stock} • Restock {row.restocked_qty} • Terpakai {row.sold_qty}
                              </p>
                            </div>
                            <span className="shrink-0 rounded-lg bg-white px-2 py-1 text-[11px] font-extrabold tabular-nums text-brand-brown ring-1 ring-brand-amber-soft">
                              Sisa: {row.system_remaining}
                            </span>
                          </div>

                          <div className="mt-2.5 flex items-center gap-2.5">
                            <label className="flex flex-1 items-center gap-2 text-xs font-bold text-brand-brown">
                              <span className="shrink-0">Fisik:</span>
                              <input
                                type="text"
                                inputMode="numeric"
                                pattern="[0-9]*"
                                aria-label={`Stok fisik ${row.stock_name}`}
                                disabled={isDayClosed}
                                placeholder="0"
                                value={raw}
                                onChange={(e) => {
                                  const cleaned = e.target.value.replace(/[^\d]/g, '');
                                  setDrafts((prev) => ({
                                    ...prev,
                                    [row.stock_item_id]: {
                                      physical: cleaned,
                                      notes: prev[row.stock_item_id]?.notes ?? '',
                                    },
                                  }));
                                  setDirty(true);
                                  setOpnameError(null);
                                }}
                                className={`h-11 w-full rounded-xl border bg-white px-3 text-right text-sm font-extrabold tabular-nums text-brand-brown focus:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange disabled:bg-stone-100 ${
                                  invalid ? 'border-rose-400' : 'border-brand-amber'
                                }`}
                              />
                            </label>
                            <div className="min-w-[84px] text-right text-xs font-extrabold tabular-nums">
                              {invalid ? (
                                <span className="text-rose-700">Tidak valid</span>
                              ) : variance === null ? (
                                <span className="text-brand-brown/70">Belum diisi</span>
                              ) : variance === 0 ? (
                                <span className="rounded-full bg-emerald-100 px-2 py-1 text-emerald-700">
                                  Cocok (0)
                                </span>
                              ) : variance < 0 ? (
                                <span className="rounded-full bg-rose-100 px-2 py-1 text-rose-700">
                                  Kurang ({variance})
                                </span>
                              ) : (
                                <span className="rounded-full bg-sky-100 px-2 py-1 text-sky-700">
                                  Lebih (+{variance})
                                </span>
                              )}
                            </div>
                          </div>

                          <input
                            type="text"
                            aria-label={`Catatan opname ${row.stock_name}`}
                            disabled={isDayClosed}
                            value={d?.notes ?? ''}
                            onChange={(e) => {
                              setDrafts((prev) => ({
                                ...prev,
                                [row.stock_item_id]: {
                                  physical: prev[row.stock_item_id]?.physical ?? '',
                                  notes: e.target.value,
                                },
                              }));
                              setDirty(true);
                            }}
                            placeholder="Catatan selisih (opsional)"
                            className="mt-2 h-10 w-full rounded-xl border border-brand-amber-soft bg-white px-3 text-xs text-brand-brown placeholder:text-brand-brown/60 focus:border-brand-orange-dark focus:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange disabled:bg-stone-100"
                          />
                        </div>
                      );
                    })}
                  </div>

                  {/* Desktop Opname Table (md+) */}
                  <div className="hidden overflow-x-auto md:block">
                    <table className="min-w-full divide-y divide-brand-amber-soft/60 text-left text-xs tabular-nums">
                      <thead className="bg-brand-cream text-[11px] font-bold uppercase text-brand-brown/80">
                        <tr>
                          <th className="sticky left-0 z-10 bg-brand-cream px-3 py-2.5">Item Stok</th>
                          <th className="px-3 py-2.5 text-right">Awal</th>
                          <th className="px-3 py-2.5 text-right">Restock</th>
                          <th className="px-3 py-2.5 text-right">Terpakai</th>
                          <th className="px-3 py-2.5 text-right">Sisa Sistem</th>
                          <th className="px-3 py-2.5 text-right">Stok Fisik</th>
                          <th className="px-3 py-2.5 text-right">Selisih</th>
                          <th className="px-3 py-2.5">Catatan</th>
                        </tr>
                      </thead>
                      <tbody className="divide-y divide-brand-amber-soft/40">
                        {filteredDailyStocks.map((row) => {
                          const d = drafts[row.stock_item_id];
                          const raw = d?.physical ?? '';
                          const parsed = parseNonNegativeInt(raw);
                          const invalid = raw.trim() !== '' && parsed === null;
                          const variance = parsed === null ? null : parsed - row.system_remaining;
                          return (
                            <tr key={row.stock_item_id}>
                              <td className="sticky left-0 bg-white px-3 py-2 font-bold text-brand-brown">
                                {row.stock_name}{' '}
                                <span className="font-normal text-brand-brown/75">({row.unit})</span>
                              </td>
                              <td className="px-3 py-2 text-right">{row.initial_stock}</td>
                              <td className="px-3 py-2 text-right">{row.restocked_qty}</td>
                              <td className="px-3 py-2 text-right font-bold">{row.sold_qty}</td>
                              <td className="px-3 py-2 text-right font-bold text-brand-brown">
                                {row.system_remaining}
                              </td>
                              <td className="px-3 py-2 text-right">
                                <input
                                  type="text"
                                  inputMode="numeric"
                                  pattern="[0-9]*"
                                  aria-label={`Stok fisik ${row.stock_name}`}
                                  disabled={isDayClosed}
                                  value={raw}
                                  onChange={(e) => {
                                    const cleaned = e.target.value.replace(/[^\d]/g, '');
                                    setDrafts((prev) => ({
                                      ...prev,
                                      [row.stock_item_id]: {
                                        physical: cleaned,
                                        notes: prev[row.stock_item_id]?.notes ?? '',
                                      },
                                    }));
                                    setDirty(true);
                                    setOpnameError(null);
                                  }}
                                  className={`h-9 w-20 rounded-lg border bg-white px-2 text-right text-xs font-bold text-brand-brown focus:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange disabled:bg-stone-100 ${
                                    invalid ? 'border-rose-400' : 'border-brand-amber'
                                  }`}
                                />
                              </td>
                              <td className="px-3 py-2 text-right font-bold">
                                {invalid ? (
                                  <span className="text-rose-700">Tidak valid</span>
                                ) : variance === null ? (
                                  <span className="text-brand-brown/70">—</span>
                                ) : variance === 0 ? (
                                  <span className="text-emerald-700">Cocok (0)</span>
                                ) : variance < 0 ? (
                                  <span className="text-rose-700">Kurang ({variance})</span>
                                ) : (
                                  <span className="text-sky-700">Lebih (+{variance})</span>
                                )}
                              </td>
                              <td className="px-3 py-2">
                                <input
                                  type="text"
                                  aria-label={`Catatan opname ${row.stock_name}`}
                                  disabled={isDayClosed}
                                  value={d?.notes ?? ''}
                                  onChange={(e) => {
                                    setDrafts((prev) => ({
                                      ...prev,
                                      [row.stock_item_id]: {
                                        physical: prev[row.stock_item_id]?.physical ?? '',
                                        notes: e.target.value,
                                      },
                                    }));
                                    setDirty(true);
                                  }}
                                  placeholder="Opsional..."
                                  className="h-9 w-36 rounded-lg border border-brand-amber-soft bg-white px-2 text-xs text-brand-brown placeholder:text-brand-brown/60 focus:border-brand-orange-dark focus:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange disabled:bg-stone-100"
                                />
                              </td>
                            </tr>
                          );
                        })}
                      </tbody>
                    </table>
                  </div>
                    </>
                  )}
                </>
              )}
            </div>
              </div>
            )}

            {/* Sticky Unsaved Opname Bar */}
            {dirty && !isDayClosed && (
              <div className="sticky bottom-20 z-20 flex flex-wrap items-center justify-between gap-2 rounded-2xl border border-brand-orange bg-brand-brown px-4 py-3 text-brand-cream shadow-lg md:bottom-4">
                <p className="text-xs font-bold">
                  Perubahan opname stok belum disimpan
                </p>
                <div className="flex items-center gap-2">
                  <button
                    type="button"
                    disabled={savingOpname}
                    onClick={handleResetOpname}
                    className="inline-flex h-10 items-center gap-1 rounded-xl border border-brand-cream/30 px-3 text-xs font-bold text-brand-cream hover:bg-brand-brown-dark disabled:opacity-50"
                  >
                    <RotateCcw className="h-3.5 w-3.5" />
                    <span>Batal</span>
                  </button>
                  <button
                    type="button"
                    disabled={savingOpname}
                    onClick={() => void handleSavePhysicalStock()}
                    className="inline-flex h-10 items-center gap-1.5 rounded-xl bg-brand-orange-dark px-4 text-xs font-extrabold text-white hover:bg-brand-orange disabled:opacity-50"
                  >
                    <Save className="h-3.5 w-3.5" />
                    <span>{savingOpname ? 'Menyimpan...' : 'Simpan Opname'}</span>
                  </button>
                </div>
              </div>
            )}

            {/* Menu Sales Table */}
            {dailySubTab === 'menu' && (
              <div className="rounded-2xl border border-brand-amber-soft bg-white p-4 shadow-sm">
                <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
                  <h3 className="text-sm font-extrabold text-brand-brown">
                    Rincian Penjualan per Menu
                  </h3>
                  <span className="text-[11px] text-brand-brown/70">Klik atau tekan Enter untuk detail nota</span>
                </div>
                {report.sales_by_menu.length === 0 ? (
                  <p className="rounded-xl border border-dashed border-brand-amber-soft py-6 text-center text-xs text-brand-brown/75">
                    Belum ada penjualan menu pada tanggal {report.business_date}.
                  </p>
                ) : (
                  <>
                    <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
                      <div className="relative min-w-[200px] flex-1">
                        <Search className="pointer-events-none absolute left-3 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-brand-brown/50" />
                        <input
                          type="text"
                          aria-label="Cari penjualan per menu"
                          value={dailyMenuSearch}
                          onChange={(e) => setDailyMenuSearch(e.target.value)}
                          placeholder="Cari nama menu..."
                          className="h-10 w-full rounded-xl border border-brand-amber-soft bg-brand-cream/30 pl-9 pr-8 text-xs text-brand-brown placeholder:text-brand-brown/50 focus:border-brand-orange focus:bg-white focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange"
                        />
                        {dailyMenuSearch && (
                          <button
                            type="button"
                            aria-label="Hapus pencarian menu"
                            onClick={() => setDailyMenuSearch('')}
                            className="absolute right-2 top-1/2 -translate-y-1/2 rounded-md p-1 text-brand-brown/50 hover:bg-brand-cream hover:text-brand-brown"
                          >
                            <X className="h-3.5 w-3.5" />
                          </button>
                        )}
                      </div>
                      {dailyMenuSearch.trim() !== '' && (
                        <span className="text-xs font-semibold tabular-nums text-brand-brown/70">
                          Menampilkan {filteredDailyMenus.length} dari {report.sales_by_menu.length} menu
                        </span>
                      )}
                    </div>
                    {filteredDailyMenus.length === 0 ? (
                      <div className="rounded-xl border border-dashed border-brand-amber-soft py-6 text-center text-xs text-brand-brown/75">
                        <p>Tidak ada menu yang cocok dengan "{dailyMenuSearch}".</p>
                        <button
                          type="button"
                          onClick={() => setDailyMenuSearch('')}
                          className="mt-2 inline-flex h-8 items-center rounded-lg border border-brand-amber-soft bg-white px-3 text-xs font-bold text-brand-brown hover:bg-brand-cream"
                        >
                          Reset Pencarian
                        </button>
                      </div>
                    ) : (
                      <div className="overflow-x-auto">
                        <table className="min-w-full divide-y divide-brand-amber-soft/60 text-left text-xs tabular-nums">
                          <thead className="bg-brand-cream text-[11px] font-bold uppercase text-brand-brown/80">
                            <tr>
                              <th className="px-3 py-2">Menu</th>
                              <th className="px-3 py-2 text-right">Terjual</th>
                              <th className="px-3 py-2 text-right">Omzet Total</th>
                              <th className="px-3 py-2 text-right">Modal (Lunas)</th>
                              <th className="px-3 py-2 text-right">Untung (Lunas)</th>
                            </tr>
                          </thead>
                          <tbody className="divide-y divide-brand-amber-soft/40">
                            {filteredDailyMenus.map((m) => {
                        const openMenuDrilldown = () => {
                          const menuOrders = dailyOrders.filter(
                            (o) =>
                              o.status !== 'VOIDED' &&
                              o.items.some(
                                (it) =>
                                  it.menu_item_id === m.menu_item_id &&
                                  it.menu_name_snapshot === m.menu_name
                              )
                          );
                          setDrilldown({
                            kind: 'menu',
                            title: `Transaksi Menu: ${m.menu_name}`,
                            subtitle: `${report.business_date} • ${m.quantity_sold} porsi • ${formatRupiah(m.total_revenue)}`,
                            menuItemId: m.menu_item_id,
                            menuName: m.menu_name,
                            orders: menuOrders,
                          });
                        };
                        return (
                          <tr
                            key={`${m.menu_item_id}-${m.menu_name}`}
                            role="button"
                            tabIndex={0}
                            aria-label={`Lihat rincian nota untuk menu ${m.menu_name}`}
                            onClick={openMenuDrilldown}
                            onKeyDown={(e) => {
                              if (e.key === 'Enter' || e.key === ' ') {
                                e.preventDefault();
                                openMenuDrilldown();
                              }
                            }}
                            className="cursor-pointer transition hover:bg-brand-cream/70 focus-visible:bg-brand-cream focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-brand-orange"
                          >
                            <td className="px-3 py-2.5 font-bold text-brand-brown">{m.menu_name}</td>
                            <td className="px-3 py-2.5 text-right font-semibold">{m.quantity_sold}</td>
                            <td className="px-3 py-2.5 text-right font-extrabold text-brand-orange">
                              <span className="inline-flex items-center gap-1">
                                {formatRupiah(m.total_revenue)}
                                <ChevronRight className="h-3.5 w-3.5 text-brand-orange/70" />
                              </span>
                            </td>
                            <td className="px-3 py-2.5 text-right font-semibold text-brand-brown/80">
                              {formatRupiah(m.paid_cost)}
                              {m.has_unset_cost && (
                                <span className="ml-1 text-[10px] font-bold text-amber-700" title="Sebagian/seluruh modal belum diisi">
                                  *
                                </span>
                              )}
                            </td>
                            <td
                              className={`px-3 py-2.5 text-right font-extrabold ${
                                m.paid_profit >= 0 ? 'text-emerald-700' : 'text-rose-700'
                              }`}
                              title={m.paid_profit < 0 ? 'Harga jual lebih rendah dari modal' : undefined}
                            >
                              {m.paid_profit < 0 ? `!!! ${formatRupiah(m.paid_profit)}` : formatRupiah(m.paid_profit)}
                            </td>
                          </tr>
                        );
                      })}
                          </tbody>
                        </table>
                      </div>
                    )}
                    {(report.revenue.total_discounts > 0 || report.revenue.unset_cost_qty > 0) && (
                      <p className="mt-2 text-[11px] text-brand-brown/65">
                        {report.revenue.total_discounts > 0
                          ? 'Catatan: Untung per menu dihitung sebelum diskon promo/voucher di tingkat nota. '
                          : ''}
                        {report.revenue.unset_cost_qty > 0
                          ? 'Tanda (*) berarti ada porsi lunas yang modalnya belum diisi.'
                          : ''}
                      </p>
                    )}
                  </>
                )}
              </div>
            )}

            {dailySubTab === 'stock' && (
            <>
            {/* Stock Movements Collapsible */}
            <div className="overflow-hidden rounded-2xl border border-brand-amber-soft bg-white shadow-sm">
              <button
                type="button"
                onClick={() => setShowMovements((v) => !v)}
                className="flex w-full items-center justify-between p-4 text-left"
              >
                <span className="inline-flex items-center gap-2 text-sm font-extrabold text-brand-brown">
                  <History className="h-4 w-4 text-brand-orange" />
                  Log Mutasi Stok (<span className="tabular-nums">{movementsTotal}</span>)
                </span>
                <span className="text-xs font-bold text-brand-orange">
                  {showMovements ? 'Sembunyikan' : 'Tampilkan'}
                </span>
              </button>
              {showMovements && (
                <div>
                  <div className="flex flex-wrap items-center gap-2 border-y border-brand-amber-soft/60 bg-brand-cream/40 px-4 py-2.5">
                    <div className="relative min-w-[180px] flex-1">
                      <Search className="pointer-events-none absolute left-3 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-brand-brown/50" />
                      <input
                        type="text"
                        aria-label="Cari log mutasi stok"
                        value={movementQuery}
                        onChange={(e) => {
                          setMovementQuery(e.target.value);
                          setMovementsPage(1);
                        }}
                        placeholder="Cari nama stok atau catatan..."
                        className="h-10 w-full rounded-xl border border-brand-amber-soft bg-white pl-9 pr-8 text-xs text-brand-brown placeholder:text-brand-brown/50 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange"
                      />
                      {movementQuery && (
                        <button
                          type="button"
                          aria-label="Hapus pencarian mutasi stok"
                          onClick={() => {
                            setMovementQuery('');
                            setMovementsPage(1);
                          }}
                          className="absolute right-2 top-1/2 -translate-y-1/2 rounded-md p-1 text-brand-brown/50 hover:bg-brand-cream hover:text-brand-brown"
                        >
                          <X className="h-3.5 w-3.5" />
                        </button>
                      )}
                    </div>
                    <select
                      aria-label="Filter jenis mutasi stok"
                      value={movementType}
                      onChange={(e) => {
                        setMovementType(e.target.value);
                        setMovementsPage(1);
                      }}
                      className="h-10 rounded-xl border border-brand-amber-soft bg-white px-3 text-xs font-semibold text-brand-brown focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange"
                    >
                      <option value="">Semua Jenis</option>
                      <option value="OPENING">Stok Awal</option>
                      <option value="RESTOCK">Restock</option>
                      <option value="SALE">Penjualan</option>
                      <option value="EDIT_ORDER">Edit Nota</option>
                      <option value="VOID_RETURN">Void Nota</option>
                      <option value="OPNAME">Opname</option>
                      <option value="RESET_DAY">Reset Hari</option>
                    </select>
                  </div>
                  {movements.length === 0 ? (
                    <div className="px-4 py-6 text-center text-xs text-brand-brown/75">
                      {movementQuery || movementType ? (
                        <div className="flex flex-col items-center gap-2">
                          <span>Tidak ada mutasi stok yang cocok dengan filter saat ini.</span>
                          <button
                            type="button"
                            onClick={() => {
                              setMovementQuery('');
                              setMovementType('');
                              setMovementsPage(1);
                            }}
                            className="inline-flex h-8 items-center rounded-lg border border-brand-amber-soft bg-white px-3 text-xs font-bold text-brand-brown hover:bg-brand-cream"
                          >
                            Reset Filter
                          </button>
                        </div>
                      ) : (
                        'Belum ada mutasi stok tercatat pada tanggal ini.'
                      )}
                    </div>
                  ) : (
                    <div className={`divide-y divide-brand-amber-soft/40 px-4 text-xs transition-opacity duration-150 ${loadingMovements ? 'opacity-60' : ''}`}>
                      {movements.map((mv) => (
                        <div key={mv.id} className="flex items-center justify-between gap-2 py-2.5">
                          <div>
                            <span className="font-bold text-brand-brown">{mv.stock_name}</span>
                            <span className="ml-2 rounded bg-brand-cream-deep px-1.5 py-0.5 text-[10px] font-bold">
                              {movementLabel(mv.movement_type)}
                            </span>
                            <p className="text-[11px] text-brand-brown/75">
                              {formatTime(mv.created_at)} • {mv.note}
                            </p>
                          </div>
                          <div className="text-right font-mono tabular-nums">
                            <span
                              className={`font-bold ${
                                mv.qty_delta >= 0 ? 'text-emerald-700' : 'text-rose-700'
                              }`}
                            >
                              {mv.qty_delta >= 0 ? `+${mv.qty_delta}` : mv.qty_delta}
                            </span>
                            <p className="text-[10px] text-brand-brown/75">Sisa: {mv.stock_after}</p>
                          </div>
                        </div>
                      ))}
                    </div>
                  )}
                  <PaginationBar
                    page={movementsPage}
                    totalPages={movementsTotalPages}
                    total={movementsTotal}
                    limit={20}
                    loading={loadingMovements}
                    onPageChange={setMovementsPage}
                    className="border-brand-amber-soft/60 bg-brand-cream/40"
                  />
                </div>
              )}
            </div>
            </>
            )}
          </div>
        ))}

      {/* ==================== TAB 2: PERFORMANCE ANALYTICS ==================== */}
      {tab === 'analytics' && (
        <div className="space-y-4">
          {/* Date Range Filter Bar (Hari Ini, Mingguan, Bulan Ini, Pilih Rentang) */}
          <div className="flex flex-wrap items-center justify-between gap-2.5 rounded-2xl border border-brand-amber-soft bg-white p-3.5 shadow-sm">
            <div className="flex flex-wrap gap-1.5">
              {(
                [
                  { key: 'today', label: 'Hari Ini' },
                  { key: '7d', label: 'Mingguan' },
                  { key: 'month', label: 'Bulan Ini' },
                  { key: 'custom', label: 'Pilih Rentang' },
                ] as Array<{ key: AnalyticsPreset; label: string }>
              ).map((p) => (
                <button
                  key={p.key}
                  type="button"
                  onClick={() => setPreset(p.key)}
                  className={`h-9 rounded-xl px-3.5 text-xs font-bold transition ${
                    preset === p.key
                      ? 'bg-brand-orange text-white shadow-sm'
                      : 'bg-brand-cream text-brand-brown hover:bg-brand-cream-deep'
                  }`}
                >
                  {p.label}
                </button>
              ))}
            </div>

            {preset === 'custom' && (
              <div className="flex flex-wrap items-center gap-2">
                <input
                  type="date"
                  value={customFrom}
                  onChange={(e) => setCustomFrom(e.target.value)}
                  className="h-9 rounded-xl border border-brand-amber-soft px-2.5 text-xs font-bold text-brand-brown"
                />
                <span className="text-xs font-bold text-brand-brown/60">s/d</span>
                <input
                  type="date"
                  value={customTo}
                  onChange={(e) => setCustomTo(e.target.value)}
                  className="h-9 rounded-xl border border-brand-amber-soft px-2.5 text-xs font-bold text-brand-brown"
                />
                <span className="text-[11px] font-medium text-brand-brown/65">Maks. 3 bulan</span>
              </div>
            )}
          </div>

          {loadingAnalytics && !analytics ? (
            <div className="rounded-2xl border border-brand-amber-soft bg-white p-10 text-center text-sm text-brand-brown/75">
              Menghitung analitik performa...
            </div>
          ) : !analytics ? (
            <div className="rounded-2xl border border-rose-200 bg-white p-8 text-center">
              <p className="text-sm font-bold text-brand-brown">
                Analitik performa gagal dimuat.
              </p>
              <button
                type="button"
                onClick={() => void loadAnalytics()}
                className="mt-3 inline-flex h-10 items-center gap-1.5 rounded-xl bg-brand-orange-dark px-4 text-xs font-bold text-white hover:bg-brand-brown"
              >
                <RefreshCw className="h-4 w-4" />
                <span>Muat Ulang</span>
              </button>
            </div>
          ) : (
            <div className="space-y-4">
              {/* Sticky Analytics Sub-Tab Switcher */}
              <div className="sticky top-0 z-20 -mx-1 bg-brand-cream/95 px-1 py-1.5 backdrop-blur-sm">
                <div
                  role="tablist"
                  aria-label="Bagian analitik performa"
                  className="grid grid-cols-3 gap-1 rounded-xl border border-brand-amber-soft bg-white p-1 shadow-sm"
                >
                  {(
                    [
                      { key: 'finance', label: 'Keuangan' },
                      { key: 'patterns', label: 'Pola & Menu' },
                      { key: 'ops', label: 'Operasional' },
                    ] as Array<{ key: AnalyticsSubTab; label: string }>
                  ).map((st) => (
                    <button
                      key={st.key}
                      type="button"
                      role="tab"
                      aria-selected={analyticsSubTab === st.key}
                      onClick={() => setAnalyticsSubTab(st.key)}
                      className={`inline-flex min-h-[44px] items-center justify-center rounded-lg px-2 text-xs font-bold transition focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange sm:min-h-[38px] ${
                        analyticsSubTab === st.key
                          ? 'bg-brand-orange-dark text-white'
                          : 'text-brand-brown/80 hover:bg-brand-cream'
                      }`}
                    >
                      {st.label}
                    </button>
                  ))}
                </div>
              </div>

              {/* Group 1: Ringkasan & Tren Keuangan */}
              {analyticsSubTab === 'finance' && (
              <section className="space-y-3">
                <h2 className="text-sm font-extrabold tracking-tight text-brand-brown">
                  Ringkasan &amp; Tren Keuangan ({analytics.from_date} – {analytics.to_date})
                </h2>

                {/* KPI Overview */}
                <div className="grid grid-cols-2 gap-3 tabular-nums sm:grid-cols-3 lg:grid-cols-4">
                  <div className="rounded-2xl border border-emerald-200 bg-white p-3.5 shadow-sm">
                    <p className="text-[11px] font-semibold text-brand-brown/75">Total Pendapatan</p>
                    <p className="mt-1 text-base font-extrabold text-emerald-700">
                      {formatRupiah(analytics.summary.total_revenue)}
                    </p>
                  </div>
                  <div className="rounded-2xl border border-amber-200 bg-amber-50/40 p-3.5 shadow-sm">
                    <p className="text-[11px] font-semibold text-brand-brown/75">Total Diskon Diberikan</p>
                    <p className="mt-1 text-base font-extrabold text-amber-800">
                      {formatRupiah(analytics.summary.total_discounts)}
                    </p>
                    <p className="mt-0.5 text-xs text-brand-brown/75">
                      {analytics.summary.discounted_orders} nota lunas
                      {analytics.summary.gross_revenue > 0
                        ? ` (${((analytics.summary.total_discounts / analytics.summary.gross_revenue) * 100).toFixed(1)}% dari omzet sebelum diskon)`
                        : ''}
                    </p>
                  </div>
                  <div className="rounded-2xl border border-rose-200 bg-white p-3.5 shadow-sm">
                    <p className="text-[11px] font-semibold text-brand-brown/75">Total Pengeluaran</p>
                    <p className="mt-1 text-base font-extrabold text-rose-700">
                      {formatRupiah(analytics.summary.total_expenses)}
                    </p>
                  </div>
                  <div className="rounded-2xl border border-emerald-200 bg-emerald-50/40 p-3.5 shadow-sm">
                    <p className="text-[11px] font-bold text-emerald-900">Untung Penjualan</p>
                    <p
                      className={`mt-1 text-base font-extrabold ${
                        analytics.summary.sales_profit >= 0 ? 'text-emerald-700' : 'text-rose-700'
                      }`}
                    >
                      {formatRupiah(analytics.summary.sales_profit)}
                    </p>
                    <p className="mt-0.5 text-[11px] text-brand-brown/75">
                      Modal {formatRupiah(analytics.summary.total_cost)}
                      {analytics.summary.total_revenue > 0
                        ? ` (${((analytics.summary.sales_profit / analytics.summary.total_revenue) * 100).toFixed(1)}%)`
                        : ''}
                    </p>
                    {analytics.summary.unset_cost_qty > 0 && (
                      <p className="mt-0.5 text-[11px] font-semibold text-amber-800">
                        {analytics.summary.unset_cost_qty} porsi ({analytics.summary.unset_cost_menu_count} menu) belum diisi modalnya
                      </p>
                    )}
                  </div>
                  <div className="rounded-2xl border border-brand-orange/40 bg-brand-cream-deep/70 p-3.5 shadow-sm">
                    <p className="text-[11px] font-bold text-brand-brown">Arus Kas Bersih</p>
                    <p className="mt-1 text-base font-extrabold text-brand-brown">
                      {formatRupiah(analytics.summary.net_profit)}
                    </p>
                  </div>
                  <div className="rounded-2xl border border-brand-amber-soft bg-white p-3.5 shadow-sm">
                    <p className="text-[11px] font-semibold text-brand-brown/75">Nota / Porsi</p>
                    <p className="mt-1 text-base font-extrabold text-brand-brown">
                      {analytics.summary.paid_orders} / {analytics.summary.total_portions}
                    </p>
                  </div>
                  <div className="rounded-2xl border border-brand-amber-soft bg-white p-3.5 shadow-sm">
                    <p className="text-[11px] font-semibold text-brand-brown/75">Rata-rata / Nota</p>
                    <p className="mt-1 text-base font-extrabold text-brand-orange">
                      {formatRupiah(analytics.summary.avg_order_value)}
                    </p>
                  </div>
                  <div className="rounded-2xl border border-brand-amber-soft bg-white p-3.5 shadow-sm">
                    <p className="text-[11px] font-semibold text-brand-brown/75">Hari Tutup / Aktif</p>
                    <p className="mt-1 text-base font-extrabold text-brand-brown">
                      {analytics.summary.closed_days_count} / {analytics.summary.active_days_count}
                    </p>
                  </div>
                </div>

                {/* Promo & Voucher Breakdown */}
                <div className="rounded-2xl border border-brand-amber-soft bg-white p-4 shadow-sm">
                  <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
                    <div>
                      <h3 className="text-sm font-extrabold text-brand-brown">
                        Rincian Diskon (Promo Instan &amp; Voucher)
                      </h3>
                      <p className="text-[11px] text-brand-brown/65">
                        Hanya menghitung nota yang sudah lunas
                      </p>
                    </div>
                    <span className="rounded-full bg-amber-100 px-3 py-1 text-xs font-extrabold text-amber-900 tabular-nums">
                      Total: {formatRupiah(analytics.summary.total_discounts)}
                    </span>
                  </div>
                  {analytics.summary.total_discounts === 0 &&
                  analytics.promo_summary.length === 0 &&
                  analytics.voucher_summary.length === 0 ? (
                    <p className="text-xs text-brand-brown/70">
                      Belum ada diskon dari promo maupun voucher pada rentang tanggal ini.
                    </p>
                  ) : (
                    <div className="grid grid-cols-1 gap-3 lg:grid-cols-2 tabular-nums">
                      <div className="rounded-xl border border-emerald-200/80 bg-emerald-50/30 p-3">
                        <div className="mb-2 flex items-center justify-between gap-2">
                          <span className="text-xs font-extrabold text-brand-brown">Promo Instan</span>
                          <span className="text-xs font-extrabold text-emerald-700">
                            {formatRupiah(analytics.summary.promo_discount_total)}
                          </span>
                        </div>
                        {analytics.promo_summary.length === 0 ? (
                          <p className="text-[11px] text-brand-brown/60">Tidak ada promo dipakai.</p>
                        ) : (
                          <div className="divide-y divide-emerald-200/60 text-xs">
                            {analytics.promo_summary.map((pm) => (
                              <div
                                key={pm.promo_name}
                                className="flex items-center justify-between gap-2 py-1.5"
                              >
                                <span className="font-semibold text-brand-brown">
                                  {pm.promo_name}{' '}
                                  <span className="font-normal text-brand-brown/65">
                                    ({pm.order_count} nota)
                                  </span>
                                </span>
                                <span className="font-bold text-emerald-700">
                                  -{formatRupiah(pm.total_discount)}
                                </span>
                              </div>
                            ))}
                          </div>
                        )}
                      </div>

                      <div className="rounded-xl border border-sky-200/80 bg-sky-50/30 p-3">
                        <div className="mb-2 flex items-center justify-between gap-2">
                          <span className="text-xs font-extrabold text-brand-brown">Voucher</span>
                          <span className="text-xs font-extrabold text-sky-700">
                            {formatRupiah(analytics.summary.voucher_discount_total)}
                          </span>
                        </div>
                        {analytics.voucher_summary.length === 0 ? (
                          <p className="text-[11px] text-brand-brown/60">Tidak ada voucher ditukar.</p>
                        ) : (
                          <div className="divide-y divide-sky-200/60 text-xs">
                            {analytics.voucher_summary.map((vc) => (
                              <div
                                key={vc.campaign_name}
                                className="flex items-center justify-between gap-2 py-1.5"
                              >
                                <span className="font-semibold text-brand-brown">
                                  {vc.campaign_name}{' '}
                                  <span className="font-normal text-brand-brown/65">
                                    ({vc.order_count} nota)
                                  </span>
                                </span>
                                <span className="font-bold text-sky-700">
                                  -{formatRupiah(vc.total_discount)}
                                </span>
                              </div>
                            ))}
                          </div>
                        )}
                      </div>
                    </div>
                  )}
                </div>

                {/* Channel Breakdown */}
                <div className="rounded-2xl border border-brand-amber-soft bg-white p-4 shadow-sm">
                  <h3 className="mb-3 text-sm font-extrabold text-brand-brown">
                    Performa Penjualan per Channel
                  </h3>
                  {analytics.by_channel.length === 0 ? (
                    <p className="text-xs text-brand-brown/75">Belum ada data transaksi pada rentang ini.</p>
                  ) : (
                    <div className="space-y-3 tabular-nums">
                      {analytics.by_channel.map((ch) => (
                        <div key={ch.channel_name} className="space-y-1">
                          <div className="flex items-center justify-between text-xs">
                            <span className="font-bold text-brand-brown">
                              {ch.channel_name}{' '}
                              <span className="font-normal text-brand-brown/70">
                                ({ch.order_count} nota)
                              </span>
                            </span>
                            <span className="font-extrabold text-brand-orange">
                              {formatRupiah(ch.revenue)} ({ch.share_percent}%)
                            </span>
                          </div>
                          <div className="h-2.5 w-full overflow-hidden rounded-full bg-brand-cream-deep">
                            <div
                              className="h-full rounded-full bg-brand-orange"
                              style={{ width: `${Math.min(100, Math.max(2, ch.share_percent))}%` }}
                            />
                          </div>
                        </div>
                      ))}
                    </div>
                  )}
                </div>

                {/* Daily Trend (Dual-Bar: Pendapatan vs Pengeluaran) */}
                <div className="rounded-2xl border border-brand-amber-soft bg-white p-4 shadow-sm">
                  <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
                    <h3 className="text-sm font-extrabold text-brand-brown">
                      Tren Harian (Pendapatan vs Pengeluaran)
                    </h3>
                    <div className="flex flex-wrap items-center gap-3 text-[11px] font-semibold text-brand-brown/75">
                      <span className="inline-flex items-center gap-1.5">
                        <span className="h-2 w-2 rounded-full bg-emerald-500" />
                        Pendapatan
                      </span>
                      <span className="inline-flex items-center gap-1.5">
                        <span className="h-2 w-2 rounded-full bg-rose-500" />
                        Pengeluaran
                      </span>
                      <span className="text-brand-brown/65">• Klik tanggal untuk rincian</span>
                    </div>
                  </div>
                  {analytics.daily_trend.length === 0 ? (
                    <p className="text-xs text-brand-brown/75">Belum ada data harian.</p>
                  ) : (
                    <div className="space-y-2.5 tabular-nums">
                      {analytics.daily_trend.map((d) => {
                        const revPct =
                          d.revenue > 0 ? Math.max(2, Math.round((d.revenue / maxTrendRev) * 100)) : 0;
                        const expPct =
                          d.expenses > 0 ? Math.max(2, Math.round((d.expenses / maxTrendRev) * 100)) : 0;
                        return (
                          <button
                            key={d.business_date}
                            type="button"
                            onClick={() => {
                              setDate(d.business_date);
                              setDailySubTab('summary');
                              setMovementsPage(1);
                              setDrilldown(null);
                              setTab('daily');
                              window.scrollTo({ top: 0, behavior: 'smooth' });
                            }}
                            className="block w-full rounded-xl border border-brand-amber-soft/60 bg-brand-cream/40 p-3 text-left text-xs transition hover:border-brand-orange hover:bg-brand-cream/80 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange"
                          >
                            <div className="flex flex-wrap items-center justify-between gap-2">
                              <div className="flex items-center gap-2">
                                <span className="font-mono font-bold text-brand-brown">
                                  {d.business_date}
                                </span>
                                <span className="rounded-full bg-white px-2 py-0.5 text-[10px] font-bold text-brand-brown/80">
                                  {d.store_status}
                                </span>
                                <span className="text-brand-brown/75">
                                  {d.order_count} nota • {d.portions_sold} porsi
                                </span>
                              </div>
                              <div className="flex flex-wrap items-center gap-3 font-bold">
                                <span className="text-emerald-700">+{formatRupiah(d.revenue)}</span>
                                <span className="text-rose-700">-{formatRupiah(d.expenses)}</span>
                                <span className="text-brand-brown">
                                  Bersih: {formatRupiah(d.net_profit)}
                                </span>
                                <ChevronRight className="h-3.5 w-3.5 text-brand-orange/70" />
                              </div>
                            </div>
                            <div className="mt-2 space-y-1">
                              <div className="h-2 w-full overflow-hidden rounded-full bg-white">
                                <div
                                  className="h-full rounded-full bg-emerald-500"
                                  style={{ width: `${revPct}%` }}
                                />
                              </div>
                              <div className="h-1.5 w-full overflow-hidden rounded-full bg-white">
                                <div
                                  className="h-full rounded-full bg-rose-500"
                                  style={{ width: `${expPct}%` }}
                                />
                              </div>
                            </div>
                          </button>
                        );
                      })}
                    </div>
                  )}
                </div>
              </section>
              )}

              {/* Group 2: Pola Ramai & Performa Menu */}
              {analyticsSubTab === 'patterns' && (
              <section className="space-y-3">
                <h2 className="text-sm font-extrabold tracking-tight text-brand-brown">
                  Pola Ramai &amp; Performa Menu
                </h2>

                {/* Peak Hours & Busiest Weekdays */}
                <div className="grid grid-cols-1 gap-3 lg:grid-cols-2">
                  <div className="rounded-2xl border border-brand-amber-soft bg-white p-4 shadow-sm">
                    <h3 className="mb-3 text-sm font-extrabold text-brand-brown">
                      Jam Ramai (Peak Hours WIB)
                    </h3>
                    {analytics.peak_hours.length === 0 ? (
                      <p className="text-xs text-brand-brown/75">Belum ada data jam ramai.</p>
                    ) : (
                      <div className="space-y-2 tabular-nums">
                        {analytics.peak_hours.map((p) => (
                          <div key={p.hour} className="flex items-center gap-2 text-xs">
                            <span className="w-12 font-mono font-bold text-brand-brown">
                              {p.label}
                            </span>
                            <div className="h-3 flex-1 overflow-hidden rounded-full bg-brand-cream-deep">
                              <div
                                className="h-full rounded-full bg-brand-orange"
                                style={{
                                  width: `${Math.max(5, Math.round((p.order_count / maxPeakOrders) * 100))}%`,
                                }}
                              />
                            </div>
                            <span className="w-20 text-right font-semibold text-brand-brown">
                              {p.order_count} nota
                            </span>
                          </div>
                        ))}
                      </div>
                    )}
                  </div>

                  <div className="rounded-2xl border border-brand-amber-soft bg-white p-4 shadow-sm">
                    <h3 className="mb-3 text-sm font-extrabold text-brand-brown">
                      Hari Tersibuk (Senin – Minggu)
                    </h3>
                    <div className="space-y-2 tabular-nums">
                      {analytics.by_weekday.map((w) => (
                        <div key={w.weekday_index} className="flex items-center gap-2 text-xs">
                          <span className="w-16 font-bold text-brand-brown">{w.label}</span>
                          <div className="h-3 flex-1 overflow-hidden rounded-full bg-brand-cream-deep">
                            <div
                              className="h-full rounded-full bg-brand-brown"
                              style={{
                                width: `${
                                  w.revenue > 0
                                    ? Math.max(4, Math.round((w.revenue / maxWeekdayRev) * 100))
                                    : 0
                                }%`,
                              }}
                            />
                          </div>
                          <span className="w-28 text-right font-semibold text-brand-brown">
                            {formatRupiah(w.revenue)}
                          </span>
                        </div>
                      ))}
                    </div>
                  </div>
                </div>

                {/* Top & Bottom Menus */}
                <div className="grid grid-cols-1 gap-3 lg:grid-cols-2">
                  <div className="rounded-2xl border border-brand-amber-soft bg-white p-4 shadow-sm">
                    <h3 className="mb-2.5 text-sm font-extrabold text-brand-brown">Menu Terlaris</h3>
                    {analytics.top_menus.length === 0 ? (
                      <p className="text-xs text-brand-brown/75">Belum ada penjualan.</p>
                    ) : (
                      <div className="divide-y divide-brand-amber-soft/40 text-xs tabular-nums">
                        {analytics.top_menus.map((m, i) => (
                                <div key={m.menu_name} className="flex items-center justify-between gap-2 py-2">
                                  <div className="min-w-0">
                                    <p className="truncate font-bold text-brand-brown">
                                      {i + 1}. {m.menu_name}
                                    </p>
                                    <p className="text-[11px] text-brand-brown/70">
                                      Modal {formatRupiah(m.paid_cost)}
                                      {m.has_unset_cost ? ' *' : ''} • Untung{' '}
                                      <span
                                        title={m.paid_profit < 0 ? 'Harga jual lebih rendah dari modal' : undefined}
                                        className={`font-bold ${
                                          m.paid_profit >= 0 ? 'text-emerald-700' : 'text-rose-700'
                                        }`}
                                      >
                                        {m.paid_profit < 0 ? `!!! ${formatRupiah(m.paid_profit)}` : formatRupiah(m.paid_profit)}
                                      </span>
                                    </p>
                                  </div>
                                  <span className="shrink-0 font-semibold text-brand-orange">
                                    {m.quantity_sold} porsi • {formatRupiah(m.total_revenue)}
                                  </span>
                                </div>
                        ))}
                      </div>
                    )}
                  </div>

                  <div className="rounded-2xl border border-brand-amber-soft bg-white p-4 shadow-sm">
                    <h3 className="mb-2.5 text-sm font-extrabold text-brand-brown">
                      Menu Kurang Laris
                    </h3>
                    {analytics.bottom_menus.length === 0 ? (
                      <p className="text-xs text-brand-brown/75">Belum ada penjualan.</p>
                    ) : (
                      <div className="divide-y divide-brand-amber-soft/40 text-xs tabular-nums">
                        {analytics.bottom_menus.map((m) => (
                          <div key={m.menu_name} className="flex items-center justify-between gap-2 py-2">
                            <div className="min-w-0">
                              <p className="truncate font-bold text-brand-brown">{m.menu_name}</p>
                              <p className="text-[11px] text-brand-brown/70">
                                Modal {formatRupiah(m.paid_cost)}
                                {m.has_unset_cost ? ' *' : ''} • Untung{' '}
                                <span
                                  title={m.paid_profit < 0 ? 'Harga jual lebih rendah dari modal' : undefined}
                                  className={`font-bold ${
                                    m.paid_profit >= 0 ? 'text-emerald-700' : 'text-rose-700'
                                  }`}
                                >
                                  {m.paid_profit < 0 ? `!!! ${formatRupiah(m.paid_profit)}` : formatRupiah(m.paid_profit)}
                                </span>
                              </p>
                            </div>
                            <span className="shrink-0 font-semibold text-brand-brown/75">
                              {m.quantity_sold} porsi • {formatRupiah(m.total_revenue)}
                            </span>
                          </div>
                        ))}
                      </div>
                    )}
                  </div>
                </div>
              </section>
              )}

              {/* Group 3: Operasional & Stok */}
              {analyticsSubTab === 'ops' && (
              <section className="space-y-3">
                <h2 className="text-sm font-extrabold tracking-tight text-brand-brown">
                  Operasional &amp; Stok
                </h2>

                {/* Per-User Nota Creation Interval */}
                <div className="rounded-2xl border border-brand-amber-soft bg-white p-4 shadow-sm">
                  <div className="mb-3 flex items-center gap-2">
                    <Clock className="h-4 w-4 text-brand-orange" />
                    <h3 className="text-sm font-extrabold text-brand-brown">
                      Interval Pembuatan Nota per Pengguna
                    </h3>
                  </div>
                  {analytics.user_order_intervals.length === 0 ? (
                    <p className="text-xs text-brand-brown/75">Belum ada data pembuatan nota.</p>
                  ) : (
                    <div className="overflow-x-auto">
                      <table className="min-w-full divide-y divide-brand-amber-soft/60 text-left text-xs tabular-nums">
                        <thead className="bg-brand-cream text-[11px] font-bold uppercase text-brand-brown/80">
                          <tr>
                            <th className="px-3 py-2">Username</th>
                            <th className="px-3 py-2 text-right">Nota Dibuat</th>
                            <th className="px-3 py-2 text-right">Rata-rata Interval</th>
                            <th className="px-3 py-2 text-right">Tercepat</th>
                            <th className="px-3 py-2 text-right">Terlama</th>
                          </tr>
                        </thead>
                        <tbody className="divide-y divide-brand-amber-soft/40">
                          {analytics.user_order_intervals.map((u) => (
                            <tr key={u.username}>
                              <td className="px-3 py-2 font-mono font-bold text-brand-brown">
                                @{u.username}
                              </td>
                              <td className="px-3 py-2 text-right font-bold">{u.orders_created}</td>
                              <td className="px-3 py-2 text-right font-extrabold text-brand-orange">
                                {formatDurationSeconds(u.avg_interval_seconds)}
                              </td>
                              <td className="px-3 py-2 text-right text-emerald-700">
                                {formatDurationSeconds(u.min_interval_seconds)}
                              </td>
                              <td className="px-3 py-2 text-right text-brand-brown/75">
                                {formatDurationSeconds(u.max_interval_seconds)}
                              </td>
                            </tr>
                          ))}
                        </tbody>
                      </table>
                    </div>
                  )}
                </div>

                {/* Stock Usage & Variance History */}
                {analytics.stock_summary.length > 0 && (
                  <div className="rounded-2xl border border-brand-amber-soft bg-white p-4 shadow-sm">
                    <h3 className="mb-3 text-sm font-extrabold text-brand-brown">
                      Ringkasan Pemakaian &amp; Selisih Stok
                    </h3>
                    <div className="overflow-x-auto">
                      <table className="min-w-full divide-y divide-brand-amber-soft/60 text-left text-xs tabular-nums">
                        <thead className="bg-brand-cream text-[11px] font-bold uppercase text-brand-brown/80">
                          <tr>
                            <th className="px-3 py-2">Item Stok</th>
                            <th className="px-3 py-2 text-right">Total Stok Masuk</th>
                            <th className="px-3 py-2 text-right">Terpakai</th>
                            <th className="px-3 py-2 text-right">Sisa Tak Terjual</th>
                            <th className="px-3 py-2 text-right">Selisih Opname</th>
                          </tr>
                        </thead>
                        <tbody className="divide-y divide-brand-amber-soft/40">
                          {analytics.stock_summary.map((s) => (
                            <tr key={s.stock_item_id}>
                              <td className="px-3 py-2 font-bold text-brand-brown">
                                {s.stock_name}{' '}
                                <span className="font-normal text-brand-brown/70">({s.unit})</span>
                              </td>
                              <td className="px-3 py-2 text-right">{s.total_supplied}</td>
                              <td className="px-3 py-2 text-right font-bold">{s.total_sold}</td>
                              <td className="px-3 py-2 text-right">{s.total_leftover}</td>
                              <td className="px-3 py-2 text-right font-bold">
                                {s.opname_days === 0 ? (
                                  <span className="text-brand-brown/65">Belum opname</span>
                                ) : s.total_variance === 0 ? (
                                  <span className="text-emerald-700">0</span>
                                ) : s.total_variance < 0 ? (
                                  <span className="text-rose-700">{s.total_variance}</span>
                                ) : (
                                  <span className="text-sky-700">+{s.total_variance}</span>
                                )}
                              </td>
                            </tr>
                          ))}
                        </tbody>
                      </table>
                    </div>
                  </div>
                )}
              </section>
              )}
            </div>
          )}
        </div>
      )}

      {/* Transaction Drilldown Sheet */}
      <BottomSheet
        open={drilldown !== null}
        title={drilldown?.title ?? ''}
        subtitle={drilldown?.subtitle}
        onClose={() => setDrilldown(null)}
      >
        {drilldown?.kind === 'orders' && (
          drilldown.orders.length === 0 ? (
            <p className="py-6 text-center text-xs text-brand-brown/60">{drilldown.emptyText}</p>
          ) : (
            <div className="space-y-2.5">
              {drilldown.orders.map((order) => {
                const badge = orderStatusBadge(order.status);
                return (
                  <div
                    key={order.id}
                    className="rounded-xl border border-brand-amber-soft bg-brand-cream/40 p-3 text-xs"
                  >
                    <div className="flex items-start justify-between gap-2">
                      <div>
                        <div className="flex flex-wrap items-center gap-1.5">
                          <span className="font-mono font-extrabold text-brand-brown">
                            {order.order_number}
                          </span>
                          <span className={`rounded-full px-2 py-0.5 text-[10px] font-bold ${badge.cls}`}>
                            {badge.label}
                          </span>
                          <span className="rounded bg-white px-1.5 py-0.5 text-[10px] font-semibold text-brand-brown/80">
                            {order.channel_name}
                          </span>
                        </div>
                        <p className="mt-0.5 text-[11px] text-brand-brown/65">
                          <span className="font-mono">{formatTimestamp(order.created_at)}</span> • @{order.waiter_name}
                          {order.customer_label ? ` • ${order.customer_label}` : ''}
                        </p>
                      </div>
                      <span className="shrink-0 text-sm font-extrabold text-brand-brown">
                        {formatRupiah(order.total_amount)}
                      </span>
                    </div>

                    <div className="mt-2 space-y-1 border-t border-brand-amber-soft/50 pt-2">
                      {order.items.map((it) => (
                        <div key={it.id} className="flex items-center justify-between gap-2 text-[11px]">
                          <span className="text-brand-brown/85">
                            {it.quantity}× {it.menu_name_snapshot}
                            {it.item_note ? ` (${it.item_note})` : ''}
                          </span>
                          <span className="font-semibold text-brand-brown">
                            {formatRupiah(it.subtotal)}
                          </span>
                        </div>
                      ))}
                    </div>

                    {order.void_reason && (
                      <p className="mt-2 rounded-lg bg-stone-100 px-2 py-1 text-[11px] text-stone-700">
                        Alasan void: {order.void_reason}
                      </p>
                    )}
                  </div>
                );
              })}
            </div>
          )
        )}

        {drilldown?.kind === 'expenses' && (
          drilldown.expenses.length === 0 ? (
            <p className="py-6 text-center text-xs text-brand-brown/60">
              Belum ada catatan pengeluaran pada tanggal ini.
            </p>
          ) : (
            <div className="space-y-2">
              {drilldown.expenses.map((ex) => (
                <div
                  key={ex.id}
                  className="flex items-start justify-between gap-2 rounded-xl border border-rose-200/80 bg-rose-50/40 p-3 text-xs"
                >
                  <div>
                    <div className="flex flex-wrap items-center gap-1.5">
                      <span className="font-bold text-brand-brown">{ex.title}</span>
                      <span className="rounded bg-white px-1.5 py-0.5 text-[10px] font-semibold text-brand-brown/80">
                        {ex.category}
                      </span>
                    </div>
                    {ex.notes && <p className="mt-0.5 text-[11px] text-brand-brown/65">{ex.notes}</p>}
                    <p className="mt-0.5 text-[10px] text-brand-brown/55">
                      <span className="font-mono">{formatTimestamp(ex.created_at)}</span> • @{ex.created_by_username}
                    </p>
                  </div>
                  <span className="shrink-0 font-extrabold text-rose-700">
                    -{formatRupiah(ex.amount)}
                  </span>
                </div>
              ))}
            </div>
          )
        )}

        {drilldown?.kind === 'net_profit' && (
          <div className="space-y-4 text-xs">
            <div className="grid grid-cols-3 gap-2 rounded-xl border border-brand-amber-soft bg-brand-cream/60 p-3 text-center">
              <div>
                <p className="text-[10px] font-semibold text-brand-brown/65">Lunas</p>
                <p className="mt-0.5 font-extrabold text-emerald-700">
                  +{formatRupiah(drilldown.paidTotal)}
                </p>
              </div>
              <div>
                <p className="text-[10px] font-semibold text-brand-brown/65">Pengeluaran</p>
                <p className="mt-0.5 font-extrabold text-rose-700">
                  -{formatRupiah(drilldown.expensesTotal)}
                </p>
              </div>
              <div>
                <p className="text-[10px] font-bold text-brand-brown">Arus Kas Bersih</p>
                <p
                  className={`mt-0.5 font-extrabold ${
                    drilldown.netProfit >= 0 ? 'text-brand-brown' : 'text-rose-700'
                  }`}
                >
                  {formatRupiah(drilldown.netProfit)}
                </p>
              </div>
            </div>

            <div>
              <h4 className="mb-2 font-extrabold text-emerald-700">
                Pemasukan — Nota Lunas ({drilldown.orders.length})
              </h4>
              {drilldown.orders.length === 0 ? (
                <p className="text-brand-brown/55">Belum ada nota lunas.</p>
              ) : (
                <div className="divide-y divide-brand-amber-soft/50 rounded-xl border border-brand-amber-soft/70">
                  {drilldown.orders.map((o) => (
                    <div key={o.id} className="flex items-center justify-between gap-2 px-3 py-2">
                      <div>
                        <span className="font-mono font-bold text-brand-brown">{o.order_number}</span>
                        <span className="ml-1.5 text-[11px] text-brand-brown/65">
                          {o.channel_name} • <span className="font-mono">{formatTimestamp(o.created_at)}</span>
                        </span>
                      </div>
                      <span className="font-extrabold text-emerald-700">
                        +{formatRupiah(o.total_amount)}
                      </span>
                    </div>
                  ))}
                </div>
              )}
            </div>

            <div>
              <h4 className="mb-2 font-extrabold text-rose-700">
                Pengeluaran Harian ({drilldown.expenses.length})
              </h4>
              {drilldown.expenses.length === 0 ? (
                <p className="text-brand-brown/55">Belum ada pengeluaran.</p>
              ) : (
                <div className="divide-y divide-rose-200/60 rounded-xl border border-rose-200/70">
                  {drilldown.expenses.map((ex) => (
                    <div key={ex.id} className="flex items-center justify-between gap-2 px-3 py-2">
                      <div>
                        <span className="font-bold text-brand-brown">{ex.title}</span>
                        <span className="ml-1.5 text-[11px] text-brand-brown/65">
                          {ex.category} • <span className="font-mono">{formatTimestamp(ex.created_at)}</span>
                        </span>
                      </div>
                      <span className="font-extrabold text-rose-700">
                        -{formatRupiah(ex.amount)}
                      </span>
                    </div>
                  ))}
                </div>
              )}
            </div>
          </div>
        )}

        {drilldown?.kind === 'menu' && (
          drilldown.orders.length === 0 ? (
            <p className="py-6 text-center text-xs text-brand-brown/60">
              Tidak ada transaksi untuk menu ini.
            </p>
          ) : (
            <div className="space-y-2.5">
              {drilldown.orders.map((order) => {
                const badge = orderStatusBadge(order.status);
                const matchingItems = order.items.filter(
                  (it) =>
                    it.menu_item_id === drilldown.menuItemId &&
                    it.menu_name_snapshot === drilldown.menuName
                );
                const menuQty = matchingItems.reduce((acc, it) => acc + it.quantity, 0);
                const menuSubtotal = matchingItems.reduce((acc, it) => acc + it.subtotal, 0);
                return (
                  <div
                    key={order.id}
                    className="flex items-center justify-between gap-2 rounded-xl border border-brand-amber-soft bg-brand-cream/40 p-3 text-xs"
                  >
                    <div>
                      <div className="flex flex-wrap items-center gap-1.5">
                        <span className="font-mono font-extrabold text-brand-brown">
                          {order.order_number}
                        </span>
                        <span className={`rounded-full px-2 py-0.5 text-[10px] font-bold ${badge.cls}`}>
                          {badge.label}
                        </span>
                        <span className="rounded bg-white px-1.5 py-0.5 text-[10px] font-semibold text-brand-brown/80">
                          {order.channel_name}
                        </span>
                      </div>
                      <p className="mt-0.5 text-[11px] text-brand-brown/65">
                        <span className="font-mono">{formatTimestamp(order.created_at)}</span> • @{order.waiter_name}
                        {order.customer_label ? ` • ${order.customer_label}` : ''}
                      </p>
                    </div>
                    <div className="text-right">
                      <p className="font-extrabold text-brand-orange">{formatRupiah(menuSubtotal)}</p>
                      <p className="text-[11px] font-semibold text-brand-brown/70">{menuQty} porsi</p>
                    </div>
                  </div>
                );
              })}
            </div>
          )
        )}
      </BottomSheet>
    </div>
  );
}
