import { useEffect, useMemo, useState } from 'react';
import { Minus, Plus, Search, Trash2 } from 'lucide-react';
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
  const [draftItems, setDraftItems] = useState<DraftItem[]>([]);
  const [customerLabel, setCustomerLabel] = useState('');
  const [notes, setNotes] = useState('');
  const [reason, setReason] = useState('');
  const [menuSearch, setMenuSearch] = useState('');
  const [localError, setLocalError] = useState<string | null>(null);

  // Price/name snapshots from the original order (preserved when editing existing menu_item_id)
  const originalSnapshotMap = useMemo(() => {
    const map = new Map<number, { name: string; price: number }>();
    if (!order) return map;
    for (const item of order.items) {
      if (!map.has(item.menu_item_id)) {
        map.set(item.menu_item_id, {
          name: item.menu_name_snapshot,
          price: item.unit_price_snapshot,
        });
      }
    }
    return map;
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

  const handleAddMenu = (menu: MenuItem) => {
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
  };

  return (
    <BottomSheet
      open={Boolean(order)}
      title="Ubah Isi Nota"
      subtitle={
        order
          ? `${order.order_number} • ${order.channel_name} • Belum Bayar`
          : ''
      }
      onClose={() => !busy && onClose()}
      footer={
        <div className="space-y-2.5">
          {order && (
            <div className="flex items-center justify-between rounded-xl bg-brand-cream px-3 py-2 text-xs">
              <div>
                <span className="text-brand-brown/70">Total Lama: </span>
                <span className="font-semibold text-brand-brown">
                  {formatRupiah(order.total_amount)}
                </span>
              </div>
              <div className="text-right">
                <span className="text-brand-brown/70">Total Baru: </span>
                <span className="text-sm font-extrabold text-brand-orange-dark">
                  {formatRupiah(draftTotal)}
                </span>
                {deltaTotal !== 0 && (
                  <span
                    className={`ml-1.5 text-[11px] font-bold ${
                      deltaTotal > 0 ? 'text-emerald-700' : 'text-rose-700'
                    }`}
                  >
                    ({deltaTotal > 0 ? '+' : ''}
                    {formatRupiah(deltaTotal)})
                  </span>
                )}
              </div>
            </div>
          )}
          <div className="grid grid-cols-2 gap-2.5">
            <button
              type="button"
              disabled={busy}
              onClick={onClose}
              className="h-11 rounded-xl border border-brand-amber-soft bg-white text-sm font-semibold text-brand-brown disabled:opacity-60"
            >
              Batal
            </button>
            <button
              type="button"
              disabled={busy || draftItems.length === 0}
              onClick={() => void handleSave()}
              className="h-11 rounded-xl bg-brand-orange text-sm font-bold text-white shadow-sm hover:bg-brand-orange-dark disabled:opacity-60"
            >
              {busy ? 'Menyimpan...' : 'Simpan Perubahan'}
            </button>
          </div>
        </div>
      }
    >
      <div className="space-y-4">
        {localError && (
          <div className="rounded-xl border border-rose-200 bg-rose-50 px-3 py-2 text-xs font-semibold text-rose-700">
            {localError}
          </div>
        )}

        {/* Current Items */}
        <div>
          <p className="mb-1.5 text-xs font-extrabold uppercase tracking-wide text-brand-brown/70">
            Item Pesanan ({draftItems.length})
          </p>
          {draftItems.length === 0 ? (
            <p className="rounded-xl border border-dashed border-brand-amber-soft py-4 text-center text-xs text-brand-brown/60">
              Belum ada item. Pilih menu di bawah untuk menambahkan.
            </p>
          ) : (
            <div className="space-y-2">
              {draftItems.map((item) => (
                <div
                  key={item.key}
                  className="rounded-xl border border-brand-amber-soft bg-brand-cream/40 p-2.5"
                >
                  <div className="flex items-center justify-between gap-2">
                    <div className="min-w-0">
                      <p className="truncate text-xs font-bold text-brand-brown">
                        {item.menu_name}
                      </p>
                      <p className="text-[11px] text-brand-brown/65">
                        {formatRupiah(item.unit_price)} × {item.quantity} ={' '}
                        <span className="font-bold text-brand-brown">
                          {formatRupiah(item.unit_price * item.quantity)}
                        </span>
                      </p>
                    </div>
                    <div className="flex shrink-0 items-center gap-1">
                      <button
                        type="button"
                        aria-label={`Kurangi ${item.menu_name}`}
                        onClick={() => handleAdjustQty(item.key, -1)}
                        className="flex h-8 w-8 items-center justify-center rounded-lg border border-brand-amber-soft bg-white text-brand-brown hover:bg-brand-cream-deep"
                      >
                        <Minus className="h-3.5 w-3.5" />
                      </button>
                      <span className="w-7 text-center text-xs font-extrabold text-brand-brown">
                        {item.quantity}
                      </span>
                      <button
                        type="button"
                        aria-label={`Tambah ${item.menu_name}`}
                        onClick={() => handleAdjustQty(item.key, 1)}
                        className="flex h-8 w-8 items-center justify-center rounded-lg border border-brand-amber-soft bg-white text-brand-brown hover:bg-brand-cream-deep"
                      >
                        <Plus className="h-3.5 w-3.5" />
                      </button>
                      <button
                        type="button"
                        aria-label={`Hapus ${item.menu_name}`}
                        onClick={() => handleRemoveItem(item.key)}
                        className="ml-0.5 flex h-8 w-8 items-center justify-center rounded-lg border border-rose-200 bg-rose-50 text-rose-600 hover:bg-rose-100"
                      >
                        <Trash2 className="h-3.5 w-3.5" />
                      </button>
                    </div>
                  </div>
                  <input
                    type="text"
                    value={item.item_note}
                    onChange={(e) => handleNoteChange(item.key, e.target.value)}
                    maxLength={200}
                    placeholder="Catatan item (opsional, mis. tanpa bawang)"
                    className="mt-2 h-8 w-full rounded-lg border border-brand-amber-soft bg-white px-2.5 text-[11px] text-brand-brown focus:border-brand-orange focus:outline-none"
                  />
                </div>
              ))}
            </div>
          )}
        </div>

        {/* Quick Add Menu */}
        <div>
          <p className="mb-1.5 text-xs font-extrabold uppercase tracking-wide text-brand-brown/70">
            Tambah Menu
          </p>
          <div className="relative mb-2">
            <Search className="pointer-events-none absolute left-3 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-brand-brown/45" />
            <input
              type="text"
              value={menuSearch}
              onChange={(e) => setMenuSearch(e.target.value)}
              placeholder="Cari menu untuk ditambah..."
              className="h-9 w-full rounded-xl border border-brand-amber-soft bg-white pl-8 pr-3 text-xs text-brand-brown focus:border-brand-orange focus:outline-none"
            />
          </div>
          <div className="grid max-h-40 grid-cols-2 gap-1.5 overflow-y-auto pr-0.5">
            {activeMenus.map((m) => (
              <button
                key={m.id}
                type="button"
                onClick={() => handleAddMenu(m)}
                className="flex flex-col items-start rounded-xl border border-brand-amber-soft bg-white px-2.5 py-2 text-left hover:border-brand-orange hover:bg-brand-cream/50"
              >
                <span className="line-clamp-1 text-xs font-bold text-brand-brown">{m.name}</span>
                <span className="mt-0.5 text-[10px] text-brand-brown/70">
                  {formatRupiah(m.price)} • Stok {m.available_stock}
                </span>
              </button>
            ))}
            {activeMenus.length === 0 && (
              <p className="col-span-2 py-2 text-center text-xs text-brand-brown/60">
                Menu tidak ditemukan.
              </p>
            )}
          </div>
        </div>

        {/* Customer / Notes / Reason */}
        <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-2">
          <div>
            <label className="mb-1 block text-xs font-bold text-brand-brown">
              Pelanggan / Meja
            </label>
            <input
              type="text"
              value={customerLabel}
              onChange={(e) => setCustomerLabel(e.target.value)}
              maxLength={120}
              placeholder="Mis. Meja 4 / Pak Budi"
              className="h-10 w-full rounded-xl border border-brand-amber-soft bg-white px-3 text-xs text-brand-brown focus:border-brand-orange focus:outline-none"
            />
          </div>
          <div>
            <label className="mb-1 block text-xs font-bold text-brand-brown">
              Catatan Nota
            </label>
            <input
              type="text"
              value={notes}
              onChange={(e) => setNotes(e.target.value)}
              maxLength={500}
              placeholder="Mis. Sambal pisah"
              className="h-10 w-full rounded-xl border border-brand-amber-soft bg-white px-3 text-xs text-brand-brown focus:border-brand-orange focus:outline-none"
            />
          </div>
        </div>

        <div>
          <label className="mb-1 block text-xs font-bold text-brand-brown">
            Alasan Perubahan <span className="font-normal text-brand-brown/60">(opsional)</span>
          </label>
          <input
            type="text"
            value={reason}
            onChange={(e) => setReason(e.target.value)}
            maxLength={500}
            placeholder="Mis. Pelanggan tambah es teh / ganti lauk"
            className="h-10 w-full rounded-xl border border-brand-amber-soft bg-white px-3 text-xs text-brand-brown focus:border-brand-orange focus:outline-none"
          />
        </div>
      </div>
    </BottomSheet>
  );
}
