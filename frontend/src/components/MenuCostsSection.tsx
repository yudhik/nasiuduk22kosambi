import { useCallback, useEffect, useMemo, useState } from 'react';
import { ChevronDown, ChevronRight, Coins, RefreshCw, RotateCcw, Save } from 'lucide-react';
import { api } from '../api/client';
import type { ToastMessage } from './ToastContainer';
import type { MenuCostsResponse, SingleMenuCostItem } from '../types';
import { formatRupiah, formatThousandsInput, parseThousandsInput } from '../utils/format';

interface MenuCostsSectionProps {
  onToast: (title: string, description?: string, tone?: ToastMessage['tone']) => void;
}

type InputMode = 'cost' | 'profit';
type FilterMode = 'all' | 'unset';

interface RowDraft {
  mode: InputMode;
  rawValue: string;
}

function draftFromItem(item: SingleMenuCostItem, mode: InputMode = 'cost'): RowDraft {
  const num = mode === 'cost' ? item.cost_price : item.unit_profit;
  return {
    mode,
    rawValue: num === null ? '' : formatThousandsInput(String(num)),
  };
}

export function MenuCostsSection({ onToast }: MenuCostsSectionProps) {
  const [data, setData] = useState<MenuCostsResponse | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [filter, setFilter] = useState<FilterMode>('all');
  const [search, setSearch] = useState('');
  const [drafts, setDrafts] = useState<Record<number, RowDraft>>({});
  const [savingId, setSavingId] = useState<number | null>(null);
  const [showCombos, setShowCombos] = useState(false);

  const loadData = useCallback(async () => {
    try {
      setLoading(true);
      setError(null);
      const res = await api.listMenuCosts();
      setData(res);
      setDrafts((prev) => {
        const next: Record<number, RowDraft> = {};
        for (const item of res.single_menus) {
          const prevMode = prev[item.menu_item_id]?.mode ?? 'cost';
          next[item.menu_item_id] = draftFromItem(item, prevMode);
        }
        return next;
      });
    } catch (err) {
      setError(err instanceof Error ? err.message : 'Gagal memuat data modal menu');
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void loadData();
  }, [loadData]);

  const filteredSingles = useMemo(() => {
    if (!data) return [];
    const q = search.trim().toLowerCase();
    return data.single_menus.filter((item) => {
      if (filter === 'unset' && item.cost_price !== null) return false;
      if (q && !item.name.toLowerCase().includes(q) && !item.category.toLowerCase().includes(q)) {
        return false;
      }
      return true;
    });
  }, [data, filter, search]);

  const handleModeSwitch = (item: SingleMenuCostItem, nextMode: InputMode) => {
    setDrafts((prev) => {
      const current = prev[item.menu_item_id] ?? draftFromItem(item, 'cost');
      if (current.mode === nextMode) return prev;
      const trimmed = current.rawValue.trim();
      if (trimmed === '') {
        return { ...prev, [item.menu_item_id]: { mode: nextMode, rawValue: '' } };
      }
      const parsed = parseThousandsInput(trimmed);
      if (Number.isNaN(parsed)) {
        return { ...prev, [item.menu_item_id]: { mode: nextMode, rawValue: '' } };
      }
      const converted = item.price - parsed;
      return {
        ...prev,
        [item.menu_item_id]: {
          mode: nextMode,
          rawValue: converted >= 0 ? formatThousandsInput(String(converted)) : '',
        },
      };
    });
  };

  const handleValueChange = (menuId: number, raw: string) => {
    const cleaned = raw.trim() === '' ? '' : formatThousandsInput(raw);
    setDrafts((prev) => ({
      ...prev,
      [menuId]: {
        mode: prev[menuId]?.mode ?? 'cost',
        rawValue: cleaned,
      },
    }));
  };

  const handleSave = async (item: SingleMenuCostItem) => {
    const draft = drafts[item.menu_item_id] ?? draftFromItem(item);
    const trimmed = draft.rawValue.trim();

    let nextCost: number | null = null;
    if (trimmed !== '') {
      const parsed = parseThousandsInput(trimmed);
      if (Number.isNaN(parsed) || parsed < 0) {
        onToast('Angka tidak valid', 'Masukkan angka 0 atau lebih.', 'error');
        return;
      }
      if (draft.mode === 'cost') {
        nextCost = parsed;
      } else {
        const computedCost = item.price - parsed;
        if (computedCost < 0) {
          onToast(
            'Untung melebihi harga jual',
            `Untung tidak bisa lebih besar dari harga jual (${formatRupiah(item.price)}).`,
            'error'
          );
          return;
        }
        nextCost = computedCost;
      }
    }

    try {
      setSavingId(item.menu_item_id);
      await api.updateMenuCost(item.menu_item_id, nextCost);
      onToast(
        nextCost === null ? 'Modal dikosongkan' : 'Modal menu disimpan',
        `${item.name}${nextCost === null ? '' : ` • Modal ${formatRupiah(nextCost)}`}`,
        'success'
      );
      await loadData();
    } catch (err) {
      onToast(
        'Gagal menyimpan modal',
        err instanceof Error ? err.message : 'Terjadi kesalahan',
        'error'
      );
    } finally {
      setSavingId(null);
    }
  };

  const handleClear = async (item: SingleMenuCostItem) => {
    try {
      setSavingId(item.menu_item_id);
      await api.updateMenuCost(item.menu_item_id, null);
      onToast('Modal dikosongkan', item.name, 'info');
      await loadData();
    } catch (err) {
      onToast(
        'Gagal mengosongkan modal',
        err instanceof Error ? err.message : 'Terjadi kesalahan',
        'error'
      );
    } finally {
      setSavingId(null);
    }
  };

  return (
    <div className="space-y-4">
      {error && (
        <div
          role="alert"
          className="rounded-xl border border-rose-200 bg-rose-50 px-4 py-3 text-sm font-medium text-rose-700"
        >
          {error}
        </div>
      )}

      {/* Summary & Filters */}
      <div className="flex flex-wrap items-center justify-between gap-3 rounded-2xl border border-brand-amber-soft bg-white p-4 shadow-sm">
        <div className="flex items-center gap-3">
          <div className="flex h-10 w-10 items-center justify-center rounded-xl bg-amber-100 text-amber-800">
            <Coins className="h-5 w-5" />
          </div>
          <div>
            <p className="text-sm font-extrabold text-brand-brown">
              Modal &amp; Untung per Menu Satuan
            </p>
            <p className="text-xs text-brand-brown/70">
              {data
                ? `${data.summary.configured_single_active} dari ${data.summary.total_single_active} menu aktif sudah diisi${
                    data.summary.unset_single_active > 0
                      ? ` • ${data.summary.unset_single_active} belum diisi`
                      : ''
                  }`
                : 'Memuat ringkasan menu...'}
            </p>
          </div>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <div className="inline-flex rounded-xl border border-brand-amber-soft bg-brand-cream p-0.5 text-xs font-bold">
            <button
              type="button"
              onClick={() => setFilter('all')}
              className={`rounded-lg px-3 py-1.5 transition ${
                filter === 'all' ? 'bg-brand-orange text-white' : 'text-brand-brown/80'
              }`}
            >
              Semua
            </button>
            <button
              type="button"
              onClick={() => setFilter('unset')}
              className={`rounded-lg px-3 py-1.5 transition ${
                filter === 'unset' ? 'bg-amber-600 text-white' : 'text-brand-brown/80'
              }`}
            >
              Belum Diisi ({data?.summary.unset_single_active ?? 0})
            </button>
          </div>

          <input
            type="text"
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            placeholder="Cari menu..."
            aria-label="Cari menu"
            className="h-9 w-40 rounded-xl border border-brand-amber-soft bg-white px-3 text-xs font-medium text-brand-brown placeholder:text-brand-brown/45 focus:border-brand-orange focus:outline-none"
          />

          <button
            type="button"
            onClick={() => void loadData()}
            className="inline-flex h-9 items-center gap-1.5 rounded-xl border border-brand-amber-soft bg-white px-3 text-xs font-bold text-brand-brown hover:bg-brand-cream-deep"
            title="Muat ulang"
            aria-label="Muat ulang modal menu"
          >
            <RefreshCw className={`h-4 w-4 ${loading ? 'animate-spin' : ''}`} />
          </button>
        </div>
      </div>

      {/* Single Menus Editable List */}
      <div className="rounded-2xl border border-brand-amber-soft bg-white p-4 shadow-sm">
        <p className="mb-3 text-xs text-brand-brown/75">
          Pilih salah satu cara isi tiap menu: isi <strong>Modal</strong> atau isi{' '}
          <strong>Untung</strong> per porsi — angka satunya otomatis dihitung dari Harga Jual.
        </p>

        {loading && !data ? (
          <p className="py-6 text-center text-xs text-brand-brown/70">Memuat daftar menu...</p>
        ) : filteredSingles.length === 0 ? (
          <p className="py-6 text-center text-xs text-brand-brown/70">
            Tidak ada menu satuan yang cocok dengan filter ini.
          </p>
        ) : (
          <div className="divide-y divide-brand-amber-soft/50">
            {filteredSingles.map((item) => {
              const draft = drafts[item.menu_item_id] ?? draftFromItem(item);
              const parsedInput =
                draft.rawValue.trim() === '' ? null : parseThousandsInput(draft.rawValue);
              const previewCost =
                parsedInput === null || Number.isNaN(parsedInput)
                  ? null
                  : draft.mode === 'cost'
                    ? parsedInput
                    : item.price - parsedInput;
              const previewProfit =
                previewCost === null ? null : item.price - previewCost;
              const isLoss = previewProfit !== null && previewProfit < 0;
              const isSaving = savingId === item.menu_item_id;

              return (
                <div
                  key={item.menu_item_id}
                  className="flex flex-col gap-3 py-3 sm:flex-row sm:items-center sm:justify-between"
                >
                  <div className="min-w-0">
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="font-bold text-sm text-brand-brown">{item.name}</span>
                      <span className="rounded-full bg-brand-cream-deep px-2 py-0.5 text-[10px] font-bold text-brand-brown/80">
                        {item.category}
                      </span>
                      {item.is_active === 0 && (
                        <span className="rounded-full bg-stone-200 px-2 py-0.5 text-[10px] font-bold text-stone-700">
                          Nonaktif
                        </span>
                      )}
                      {item.cost_price === null ? (
                        <span className="rounded-full bg-amber-100 px-2 py-0.5 text-[10px] font-bold text-amber-800">
                          Belum diisi
                        </span>
                      ) : isLoss ? (
                        <span
                          title="Harga jual lebih rendah dari modal (jual rugi). Periksa kembali jika bukan diskon habiskan stok."
                          className="rounded-full border border-rose-300 bg-rose-100 px-2 py-0.5 text-[10px] font-extrabold text-rose-800"
                        >
                          !!! Harga jual &lt; modal
                        </span>
                      ) : null}
                    </div>
                    <div className="mt-1 flex flex-wrap items-center gap-x-3 gap-y-1 text-xs tabular-nums text-brand-brown/75">
                      <span>
                        Harga Jual: <strong className="text-brand-brown">{formatRupiah(item.price)}</strong>
                      </span>
                      <span>
                        Modal:{' '}
                        <strong className="text-brand-brown">
                          {previewCost === null ? '—' : formatRupiah(previewCost)}
                        </strong>
                      </span>
                      <span>
                        Untung:{' '}
                        <strong
                          className={
                            previewProfit === null
                              ? 'text-brand-brown/60'
                              : previewProfit >= 0
                                ? 'text-emerald-700'
                                : 'text-rose-700'
                          }
                        >
                          {previewProfit === null ? '—' : formatRupiah(previewProfit)}
                        </strong>
                      </span>
                    </div>
                  </div>

                  <div className="flex flex-wrap items-center gap-2">
                    <div className="inline-flex rounded-xl border border-brand-amber-soft bg-brand-cream p-0.5 text-[11px] font-bold">
                      <button
                        type="button"
                        onClick={() => handleModeSwitch(item, 'cost')}
                        className={`rounded-lg px-2.5 py-1.5 transition ${
                          draft.mode === 'cost'
                            ? 'bg-brand-brown text-white'
                            : 'text-brand-brown/75'
                        }`}
                      >
                        Isi Modal
                      </button>
                      <button
                        type="button"
                        onClick={() => handleModeSwitch(item, 'profit')}
                        className={`rounded-lg px-2.5 py-1.5 transition ${
                          draft.mode === 'profit'
                            ? 'bg-emerald-700 text-white'
                            : 'text-brand-brown/75'
                        }`}
                      >
                        Isi Untung
                      </button>
                    </div>

                    <div className="relative">
                      <span className="pointer-events-none absolute left-2.5 top-1/2 -translate-y-1/2 text-xs font-bold text-brand-brown/60">
                        Rp
                      </span>
                      <input
                        type="text"
                        inputMode="numeric"
                        value={draft.rawValue}
                        onChange={(e) => handleValueChange(item.menu_item_id, e.target.value)}
                        onKeyDown={(e) => {
                          if (e.key === 'Enter') {
                            e.preventDefault();
                            void handleSave(item);
                          }
                        }}
                        placeholder="0"
                        aria-label={`${draft.mode === 'cost' ? 'Modal' : 'Untung'} untuk ${item.name}`}
                        className="h-10 w-32 rounded-xl border border-brand-amber-soft bg-white pl-8 pr-2.5 text-right text-xs font-bold tabular-nums text-brand-brown focus:border-brand-orange focus:outline-none"
                      />
                    </div>

                    <button
                      type="button"
                      disabled={isSaving}
                      onClick={() => void handleSave(item)}
                      className="inline-flex h-10 items-center gap-1 rounded-xl bg-brand-orange px-3 text-xs font-bold text-white hover:bg-brand-orange-dark disabled:opacity-60"
                    >
                      <Save className="h-3.5 w-3.5" />
                      <span>Simpan</span>
                    </button>

                    {item.cost_price !== null && (
                      <button
                        type="button"
                        disabled={isSaving}
                        onClick={() => void handleClear(item)}
                        title="Kosongkan modal (tandai belum diisi)"
                        aria-label={`Kosongkan modal ${item.name}`}
                        className="inline-flex h-10 items-center justify-center rounded-xl border border-brand-amber-soft bg-white px-2.5 text-xs font-bold text-brand-brown/80 hover:bg-brand-cream-deep disabled:opacity-60"
                      >
                        <RotateCcw className="h-3.5 w-3.5" />
                      </button>
                    )}
                  </div>
                </div>
              );
            })}
          </div>
        )}
      </div>

      {/* Combo Menus Read-Only Auto-Calculated Section */}
      {data && data.combo_menus.length > 0 && (
        <div className="rounded-2xl border border-brand-amber-soft bg-white p-4 shadow-sm">
          <button
            type="button"
            aria-expanded={showCombos}
            onClick={() => setShowCombos((v) => !v)}
            className="flex w-full items-center justify-between text-left"
          >
            <div>
              <span className="text-sm font-extrabold text-brand-brown">
                Menu Paket / Kombinasi ({data.combo_menus.length})
              </span>
              <p className="text-[11px] text-brand-brown/65">
                Modal dihitung otomatis dari gabungan menu satuan penyusunnya (tidak perlu diisi manual)
              </p>
            </div>
            {showCombos ? (
              <ChevronDown className="h-4 w-4 text-brand-brown/70" />
            ) : (
              <ChevronRight className="h-4 w-4 text-brand-brown/70" />
            )}
          </button>

          {showCombos && (
            <div className="mt-3 divide-y divide-brand-amber-soft/50 text-xs tabular-nums">
              {data.combo_menus.map((c) => (
                <div key={c.menu_item_id} className="flex flex-wrap items-center justify-between gap-2 py-2.5">
                  <div>
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="font-bold text-brand-brown">{c.name}</span>
                      {c.computed_profit !== null && c.computed_profit < 0 && (
                        <span
                          title="Harga jual lebih rendah dari modal (jual rugi). Periksa kembali jika bukan diskon habiskan stok."
                          className="rounded-full border border-rose-300 bg-rose-100 px-2 py-0.5 text-[10px] font-extrabold text-rose-800"
                        >
                          !!! Harga jual &lt; modal
                        </span>
                      )}
                    </div>
                    <span className="text-brand-brown/70">
                      Harga Jual: {formatRupiah(c.price)}
                    </span>
                    {c.missing_components.length > 0 && (
                      <p className="mt-0.5 text-[11px] text-amber-700">
                        Menunggu modal komponen: {c.missing_components.join(', ')}
                      </p>
                    )}
                  </div>
                  <div className="text-right">
                    {c.computed_cost_price === null ? (
                      <span className="rounded-full bg-amber-100 px-2.5 py-0.5 text-[11px] font-bold text-amber-800">
                        Belum lengkap
                      </span>
                    ) : (
                      <div className="flex items-center gap-3">
                        <span className="text-brand-brown/75">
                          Modal: <strong className="text-brand-brown">{formatRupiah(c.computed_cost_price)}</strong>
                        </span>
                        <span
                          className={`font-extrabold ${
                            (c.computed_profit ?? 0) >= 0 ? 'text-emerald-700' : 'text-rose-700'
                          }`}
                        >
                          Untung: {formatRupiah(c.computed_profit ?? 0)}
                        </span>
                      </div>
                    )}
                  </div>
                </div>
              ))}
            </div>
          )}
        </div>
      )}
    </div>
  );
}
