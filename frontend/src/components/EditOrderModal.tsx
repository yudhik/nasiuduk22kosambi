import { useEffect, useId, useMemo, useState } from 'react';
import { AlertCircle, Minus, Plus, Search, Trash2, X } from 'lucide-react';
import { BottomSheet } from './BottomSheet';
import type { MenuItem, OrderDetail, UpdateOrderPayload } from '../types';
import { formatRupiah } from '../utils/format';

interface EditOrderModalProps {
  order: OrderDetail | null;
  menus: MenuItem[];
  busy: boolean;
  onClose: () => void;
  onSubmit: (orderId: number, payload: UpdateOrderPayload) => Promise<void>;
}

interface DraftItem {
  key: string;
  menu_item_id: number;
  menu_name: string;
  unit_price: number;
  quantity: number;
  item_note: string;
}

export function EditOrderModal({
  order,
  menus,
  busy,
  onClose,
  onSubmit,
}: EditOrderModalProps) {
  const customerInputId = useId();
  const notesInputId = useId();
  const reasonInputId = useId();
  const searchInputId = useId();

  const [draftItems, setDraftItems] = useState<DraftItem[]>([]);
  const [customerLabel, setCustomerLabel] = useState('');
  const [notes, setNotes] = useState('');
  const [reason, setReason] = useState('');
  const [menuSearch, setMenuSearch] = useState('');
  const [localError, setLocalError] = useState<string | null>(null);

  // Price/name snapshots and original quantities from the order (preserved when editing existing menu_item_id)
  const { originalSnapshotMap, originalMenuQtyMap } = useMemo(() => {
    const snapMap = new Map<number, { name: string; price: number }>();
    const qtyMap = new Map<number, number>();
    if (!order) return { originalSnapshotMap: snapMap, originalMenuQtyMap: qtyMap };
    for (const item of order.items) {
      if (!snapMap.has(item.menu_item_id)) {
        snapMap.set(item.menu_item_id, {
          name: item.menu_name_snapshot,
          price: item.unit_price_snapshot,
        });
      }
      qtyMap.set(item.menu_item_id, (qtyMap.get(item.menu_item_id) ?? 0) + item.quantity);
    }
    return { originalSnapshotMap: snapMap, originalMenuQtyMap: qtyMap };
  }, [order]);

  useEffect(() => {
    if (!order) return;
    setDraftItems(
      order.items.map((item, idx) => ({
        key: `${item.id}-${idx}`,
        menu_item_id: item.menu_item_id,
        menu_name: item.menu_name_snapshot,
        unit_price: item.unit_price_snapshot,
        quantity: item.quantity,
        item_note: item.item_note,
      }))
    );
    setCustomerLabel(order.customer_label);
    setNotes(order.notes);
    setReason('');
    setMenuSearch('');
    setLocalError(null);
  }, [order]);

  const draftMenuQtyMap = useMemo(() => {
    const map = new Map<number, number>();
    for (const item of draftItems) {
      map.set(item.menu_item_id, (map.get(item.menu_item_id) ?? 0) + item.quantity);
    }
    return map;
  }, [draftItems]);

  // Effective additional units still available for each menu (respects net-delta stock math)
  const getEffectiveRemaining = (menu: MenuItem) => {
    const origQty = originalMenuQtyMap.get(menu.id) ?? 0;
    const draftQty = draftMenuQtyMap.get(menu.id) ?? 0;
    const extraNeeded = draftQty - origQty;
    return Math.max(0, menu.available_stock - extraNeeded);
  };

  const activeMenus = useMemo(() => {
    const q = menuSearch.trim().toLowerCase();
    return menus
      .filter((m) => m.is_active === 1)
      .filter((m) => !q || m.name.toLowerCase().includes(q) || m.category.toLowerCase().includes(q));
  }, [menus, menuSearch]);

  const draftTotal = useMemo(
    () => draftItems.reduce((sum, item) => sum + item.unit_price * item.quantity, 0),
    [draftItems]
  );

  const deltaTotal = order ? draftTotal - order.total_amount : 0;

  const hasChanges = useMemo(() => {
    if (!order) return false;
    if (customerLabel.trim() !== order.customer_label) return true;
    if (notes.trim() !== order.notes) return true;
    if (draftItems.length !== order.items.length) return true;
    return draftItems.some((draft, idx) => {
      const orig = order.items[idx];
      return (
        draft.menu_item_id !== orig.menu_item_id ||
        draft.quantity !== orig.quantity ||
        draft.item_note.trim() !== orig.item_note
      );
    });
  }, [order, customerLabel, notes, draftItems]);

  const handleAddMenu = (menu: MenuItem) => {
    if (getEffectiveRemaining(menu) <= 0) {
      setLocalError(`Stok "${menu.name}" tidak mencukupi untuk ditambah lagi.`);
      return;
    }
    setLocalError(null);
    const snap = originalSnapshotMap.get(menu.id);
    const unitPrice = snap ? snap.price : menu.price;
    const menuName = snap ? snap.name : menu.name;

    setDraftItems((prev) => {
      // Increment existing row without a custom note if present, otherwise add a new line
      const existingIdx = prev.findIndex(
        (d) => d.menu_item_id === menu.id && d.item_note.trim() === ''
      );
      if (existingIdx >= 0) {
        return prev.map((d, i) =>
          i === existingIdx ? { ...d, quantity: d.quantity + 1 } : d
        );
      }
      return [
        ...prev,
        {
          key: `new-${menu.id}-${Date.now()}-${Math.random()}`,
          menu_item_id: menu.id,
          menu_name: menuName,
          unit_price: unitPrice,
          quantity: 1,
          item_note: '',
        },
      ];
    });
  };

  const handleAdjustQty = (key: string, diff: number) => {
    setLocalError(null);
    if (diff > 0) {
      const target = draftItems.find((i) => i.key === key);
      if (target) {
        const menu = menus.find((m) => m.id === target.menu_item_id);
        if (menu && getEffectiveRemaining(menu) <= 0) {
          setLocalError(`Stok "${target.menu_name}" sudah habis untuk ditambah.`);
          return;
        }
      }
    }
    setDraftItems((prev) =>
      prev
        .map((item) => (item.key === key ? { ...item, quantity: item.quantity + diff } : item))
        .filter((item) => item.quantity > 0)
    );
  };

  const handleRemoveItem = (key: string) => {
    setLocalError(null);
    setDraftItems((prev) => prev.filter((item) => item.key !== key));
  };

  const handleNoteChange = (key: string, value: string) => {
    setDraftItems((prev) =>
      prev.map((item) => (item.key === key ? { ...item, item_note: value } : item))
    );
  };

  const handleSave = async () => {
    if (!order) return;
    if (draftItems.length === 0) {
      setLocalError('Nota harus memiliki minimal 1 item makanan/minuman.');
      return;
    }
    setLocalError(null);
    try {
      await onSubmit(order.id, {
        customer_label: customerLabel.trim(),
        notes: notes.trim(),
        reason: reason.trim() || undefined,
        expected_edit_version: order.edit_version,
        items: draftItems.map((d) => ({
          menu_item_id: d.menu_item_id,
          quantity: d.quantity,
          item_note: d.item_note.trim() || undefined,
        })),
      });
    } catch (err) {
      setLocalError(err instanceof Error ? err.message : 'Gagal menyimpan perubahan nota.');
    }
  };

  const totalPortions = useMemo(
    () => draftItems.reduce((sum, item) => sum + item.quantity, 0),
    [draftItems]
  );

  return (
    <BottomSheet
      open={Boolean(order)}
      title="Ubah Isi Nota"
      subtitle={
        order ? `${order.order_number} • ${order.channel_name} • Belum Bayar` : ''
      }
      onClose={() => !busy && onClose()}
      footer={
        <div className="space-y-3">
          {order && (
            <div className="flex items-center justify-between gap-3 rounded-xl border border-brand-amber-soft bg-white px-3.5 py-2.5 tabular-nums">
              <div className="min-w-0">
                <p className="text-[11px] font-medium text-brand-brown/70">Total Sebelumnya</p>
                <p className="text-xs font-bold text-brand-brown">
                  {formatRupiah(order.total_amount)}
                </p>
              </div>
              <div className="text-right">
                <p className="text-[11px] font-medium text-brand-brown/70">
                  Total Baru ({totalPortions} item)
                </p>
                <div className="flex items-baseline justify-end gap-1.5">
                  <span className="text-base font-extrabold text-brand-orange-dark">
                    {formatRupiah(draftTotal)}
                  </span>
                  {deltaTotal !== 0 && (
                    <span
                      className={`rounded-md px-1.5 py-0.5 text-[11px] font-bold ${
                        deltaTotal > 0
                          ? 'bg-emerald-50 text-emerald-800'
                          : 'bg-rose-50 text-rose-800'
                      }`}
                    >
                      {deltaTotal > 0 ? '+' : ''}
                      {formatRupiah(deltaTotal)}
                    </span>
                  )}
                </div>
              </div>
            </div>
          )}
          <div className="grid grid-cols-2 gap-2.5">
            <button
              type="button"
              disabled={busy}
              onClick={onClose}
              className="h-11 rounded-xl border border-brand-amber-soft bg-white text-sm font-semibold text-brand-brown transition hover:bg-brand-cream focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange active:scale-[0.99] disabled:opacity-60"
            >
              Batal
            </button>
            <button
              type="button"
              disabled={busy || draftItems.length === 0 || !hasChanges}
              onClick={() => void handleSave()}
              className="h-11 rounded-xl bg-brand-orange text-sm font-bold text-white shadow-sm transition hover:bg-brand-orange-dark focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange focus-visible:ring-offset-1 active:scale-[0.99] disabled:cursor-not-allowed disabled:bg-brand-cream-deep disabled:text-brand-brown/55 disabled:shadow-none"
            >
              {busy
                ? 'Menyimpan...'
                : !hasChanges
                  ? 'Belum Ada Perubahan'
                  : 'Simpan Perubahan'}
            </button>
          </div>
        </div>
      }
    >
      <div className="space-y-5">
        {localError && (
          <div
            role="alert"
            className="flex items-start gap-2 rounded-xl border border-rose-300 bg-rose-50 px-3.5 py-2.5 text-xs font-semibold text-rose-800"
          >
            <AlertCircle className="mt-0.5 h-4 w-4 shrink-0 text-rose-600" />
            <span>{localError}</span>
          </div>
        )}

        {/* Current Items */}
        <section aria-label="Daftar item pesanan">
          <div className="mb-2 flex items-center justify-between">
            <h4 className="text-xs font-extrabold text-brand-brown">
              Daftar Pesanan
            </h4>
            <span className="text-[11px] font-semibold text-brand-brown/70 tabular-nums">
              {draftItems.length} baris • {totalPortions} porsi
            </span>
          </div>

          {draftItems.length === 0 ? (
            <div className="rounded-xl border border-dashed border-brand-amber bg-brand-cream/40 px-4 py-5 text-center">
              <p className="text-xs font-semibold text-brand-brown">
                Semua item telah dihapus
              </p>
              <p className="mt-0.5 text-[11px] text-brand-brown/70">
                Pilih minimal 1 menu di bawah untuk menyimpan perubahan.
              </p>
            </div>
          ) : (
            <div className="space-y-2.5">
              {draftItems.map((item) => {
                const origQty = originalMenuQtyMap.get(item.menu_item_id) ?? 0;
                const draftQty = draftMenuQtyMap.get(item.menu_item_id) ?? 0;
                const isNewMenu = origQty === 0;
                const isQtyChanged = !isNewMenu && draftQty !== origQty;

                return (
                  <div
                    key={item.key}
                    className="rounded-xl border border-brand-amber-soft bg-brand-cream/45 p-3"
                  >
                    <div className="flex items-start justify-between gap-2.5">
                      <div className="min-w-0 flex-1">
                        <div className="flex flex-wrap items-center gap-1.5">
                          <p className="truncate text-sm font-bold text-brand-brown">
                            {item.menu_name}
                          </p>
                          {isNewMenu && (
                            <span className="rounded-full bg-emerald-100 px-2 py-0.5 text-[10px] font-bold text-emerald-800">
                              Baru
                            </span>
                          )}
                          {isQtyChanged && (
                            <span className="rounded-full bg-sky-100 px-2 py-0.5 text-[10px] font-bold text-sky-800 tabular-nums">
                              {origQty}→{draftQty}
                            </span>
                          )}
                        </div>
                        <div className="mt-0.5 flex flex-wrap items-baseline gap-x-1.5 text-xs tabular-nums">
                          <span className="font-extrabold text-brand-brown">
                            {formatRupiah(item.unit_price * item.quantity)}
                          </span>
                          <span className="text-[11px] text-brand-brown/65">
                            ({formatRupiah(item.unit_price)} × {item.quantity})
                          </span>
                        </div>
                      </div>

                      <div className="flex shrink-0 items-center gap-1">
                        <button
                          type="button"
                          aria-label={`Kurangi ${item.menu_name}`}
                          onClick={() => handleAdjustQty(item.key, -1)}
                          className="flex h-10 w-10 items-center justify-center rounded-xl border border-brand-amber-soft bg-white text-brand-brown transition hover:bg-brand-cream-deep focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange active:scale-95"
                        >
                          <Minus className="h-4 w-4" />
                        </button>
                        <span className="w-8 text-center text-sm font-extrabold text-brand-brown tabular-nums">
                          {item.quantity}
                        </span>
                        <button
                          type="button"
                          aria-label={`Tambah ${item.menu_name}`}
                          onClick={() => handleAdjustQty(item.key, 1)}
                          className="flex h-10 w-10 items-center justify-center rounded-xl border border-brand-amber-soft bg-white text-brand-brown transition hover:bg-brand-cream-deep focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange active:scale-95"
                        >
                          <Plus className="h-4 w-4" />
                        </button>
                        <button
                          type="button"
                          aria-label={`Hapus ${item.menu_name}`}
                          onClick={() => handleRemoveItem(item.key)}
                          className="ml-0.5 flex h-10 w-10 items-center justify-center rounded-xl border border-rose-200 bg-rose-50 text-rose-700 transition hover:bg-rose-100 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-rose-500 active:scale-95"
                        >
                          <Trash2 className="h-4 w-4" />
                        </button>
                      </div>
                    </div>

                    <input
                      type="text"
                      aria-label={`Catatan untuk ${item.menu_name}`}
                      value={item.item_note}
                      onChange={(e) => handleNoteChange(item.key, e.target.value)}
                      maxLength={200}
                      placeholder="Catatan item (opsional, mis. tanpa bawang)"
                      className="mt-2.5 h-10 w-full rounded-xl border border-brand-amber-soft bg-white px-3 text-xs text-brand-brown placeholder:text-brand-brown/50 focus:border-brand-orange focus:outline-none focus:ring-2 focus:ring-brand-orange/25"
                    />
                  </div>
                );
              })}
            </div>
          )}
        </section>

        {/* Quick Add Menu */}
        <section
          aria-label="Tambah menu ke nota"
          className="border-t border-brand-amber-soft/70 pt-4"
        >
          <div className="mb-2 flex items-center justify-between">
            <label htmlFor={searchInputId} className="text-xs font-extrabold text-brand-brown">
              Tambah Menu
            </label>
            <span className="text-[11px] text-brand-brown/65">Ketuk menu untuk menambah +1</span>
          </div>

          <div className="relative mb-2.5">
            <Search className="pointer-events-none absolute left-3 top-1/2 h-4 w-4 -translate-y-1/2 text-brand-brown/50" />
            <input
              id={searchInputId}
              type="text"
              value={menuSearch}
              onChange={(e) => setMenuSearch(e.target.value)}
              placeholder="Cari nama menu atau kategori..."
              className="h-10 w-full rounded-xl border border-brand-amber-soft bg-white pl-9 pr-9 text-xs text-brand-brown placeholder:text-brand-brown/50 focus:border-brand-orange focus:outline-none focus:ring-2 focus:ring-brand-orange/25"
            />
            {menuSearch && (
              <button
                type="button"
                aria-label="Hapus pencarian menu"
                onClick={() => setMenuSearch('')}
                className="absolute right-1.5 top-1/2 flex h-7 w-7 -translate-y-1/2 items-center justify-center rounded-lg text-brand-brown/60 hover:bg-brand-cream hover:text-brand-brown"
              >
                <X className="h-3.5 w-3.5" />
              </button>
            )}
          </div>

          <div className="grid max-h-48 grid-cols-2 gap-2 overflow-y-auto pr-0.5">
            {activeMenus.map((m) => {
              const remaining = getEffectiveRemaining(m);
              const outOfStock = remaining <= 0;
              return (
                <button
                  key={m.id}
                  type="button"
                  disabled={outOfStock}
                  onClick={() => handleAddMenu(m)}
                  className={`flex min-h-[56px] flex-col justify-between rounded-xl border px-3 py-2 text-left transition focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange ${
                    outOfStock
                      ? 'cursor-not-allowed border-stone-200 bg-stone-50 opacity-60'
                      : 'border-brand-amber-soft bg-white hover:border-brand-orange hover:bg-brand-cream/60 active:scale-[0.98]'
                  }`}
                >
                  <span className="line-clamp-1 text-xs font-bold text-brand-brown">
                    {m.name}
                  </span>
                  <div className="mt-1 flex items-center justify-between gap-1 text-[11px] tabular-nums">
                    <span className="font-semibold text-brand-brown/80">
                      {formatRupiah(m.price)}
                    </span>
                    <span
                      className={`rounded-md px-1.5 py-0.5 text-[10px] font-bold ${
                        outOfStock
                          ? 'bg-rose-100 text-rose-700'
                          : 'bg-brand-cream-deep text-brand-brown'
                      }`}
                    >
                      {outOfStock ? 'Habis' : `Stok ${remaining}`}
                    </span>
                  </div>
                </button>
              );
            })}
            {activeMenus.length === 0 && (
              <p className="col-span-2 rounded-xl bg-brand-cream/50 py-3 text-center text-xs text-brand-brown/70">
                Menu &ldquo;{menuSearch}&rdquo; tidak ditemukan.
              </p>
            )}
          </div>
        </section>

        {/* Customer / Notes / Reason */}
        <section
          aria-label="Detail tambahan nota"
          className="space-y-3 border-t border-brand-amber-soft/70 pt-4"
        >
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
            <div>
              <label
                htmlFor={customerInputId}
                className="mb-1 block text-xs font-bold text-brand-brown"
              >
                Pelanggan / Meja
              </label>
              <input
                id={customerInputId}
                type="text"
                value={customerLabel}
                onChange={(e) => setCustomerLabel(e.target.value)}
                maxLength={120}
                placeholder="Mis. Meja 4 / Pak Budi"
                className="h-10 w-full rounded-xl border border-brand-amber-soft bg-white px-3 text-xs text-brand-brown placeholder:text-brand-brown/50 focus:border-brand-orange focus:outline-none focus:ring-2 focus:ring-brand-orange/25"
              />
            </div>
            <div>
              <label
                htmlFor={notesInputId}
                className="mb-1 block text-xs font-bold text-brand-brown"
              >
                Catatan Nota
              </label>
              <input
                id={notesInputId}
                type="text"
                value={notes}
                onChange={(e) => setNotes(e.target.value)}
                maxLength={500}
                placeholder="Mis. Sambal pisah"
                className="h-10 w-full rounded-xl border border-brand-amber-soft bg-white px-3 text-xs text-brand-brown placeholder:text-brand-brown/50 focus:border-brand-orange focus:outline-none focus:ring-2 focus:ring-brand-orange/25"
              />
            </div>
          </div>

          <div>
            <label
              htmlFor={reasonInputId}
              className="mb-1 block text-xs font-bold text-brand-brown"
            >
              Alasan Perubahan{' '}
              <span className="font-normal text-brand-brown/65">(opsional)</span>
            </label>
            <input
              id={reasonInputId}
              type="text"
              value={reason}
              onChange={(e) => setReason(e.target.value)}
              maxLength={500}
              placeholder="Mis. Pelanggan tambah es teh / ganti lauk"
              className="h-10 w-full rounded-xl border border-brand-amber-soft bg-white px-3 text-xs text-brand-brown placeholder:text-brand-brown/50 focus:border-brand-orange focus:outline-none focus:ring-2 focus:ring-brand-orange/25"
            />
          </div>
        </section>
      </div>
    </BottomSheet>
  );
}
