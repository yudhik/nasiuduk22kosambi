import { useEffect, useId, useMemo, useState } from 'react';
import { Banknote, CheckCircle2, QrCode, Smartphone } from 'lucide-react';
import { BottomSheet } from './BottomSheet';
import type { OrderDetail, PaymentMethod, PaymentSettings, PayOrderPayload } from '../types';
import {
  formatRupiah,
  formatThousandsInput,
  parseThousandsInput,
} from '../utils/format';

interface PayOrderModalProps {
  order: OrderDetail | null;
  paymentSettings?: PaymentSettings | null;
  submitting: boolean;
  onClose: () => void;
  onConfirm: (order: OrderDetail, payload: PayOrderPayload) => Promise<void>;
}

const MAX_CASH_RECEIVED = 1_000_000_000;

export function PayOrderModal({
  order,
  paymentSettings,
  submitting,
  onClose,
  onConfirm,
}: PayOrderModalProps) {
  const cashInputId = useId();
  const [method, setMethod] = useState<PaymentMethod>('CASH');
  const [cashText, setCashText] = useState('');
  const [localError, setLocalError] = useState<string | null>(null);

  useEffect(() => {
    if (!order) return;
    setMethod('CASH');
    setCashText(order.total_amount === 0 ? '0' : formatThousandsInput(String(order.total_amount)));
    setLocalError(null);
  }, [order]);

  const totalAmount = order?.total_amount ?? 0;
  const minCash = Math.max(1, paymentSettings?.min_cash_payment ?? 1);
  const minQris = Math.max(1, paymentSettings?.min_qris_payment ?? 1);
  const hasDiscount = (order?.discount_amount ?? 0) > 0;

  const minPaymentError = useMemo(() => {
    if (!order) return null;
    if (method === 'CASH' && totalAmount < minCash) {
      const qrisOk = totalAmount >= minQris;
      if (qrisOk && hasDiscount) {
        return `Total tagihan ${formatRupiah(totalAmount)} kurang dari minimal bayar Tunai (${formatRupiah(minCash)}). Pilih QRIS atau hapus promo/voucher dulu.`;
      }
      if (qrisOk) {
        return `Total tagihan ${formatRupiah(totalAmount)} kurang dari minimal bayar Tunai (${formatRupiah(minCash)}). Pilih QRIS.`;
      }
      if (hasDiscount) {
        return `Total tagihan ${formatRupiah(totalAmount)} kurang dari minimal bayar Tunai (${formatRupiah(minCash)}). Hapus promo/voucher dulu.`;
      }
      return `Total tagihan ${formatRupiah(totalAmount)} kurang dari minimal bayar Tunai (${formatRupiah(minCash)}).`;
    }
    if (method === 'QRIS' && totalAmount < minQris) {
      const cashOk = totalAmount >= minCash;
      if (cashOk && hasDiscount) {
        return `Total tagihan ${formatRupiah(totalAmount)} kurang dari minimal bayar QRIS (${formatRupiah(minQris)}). Pilih Tunai atau hapus promo/voucher dulu.`;
      }
      if (cashOk) {
        return `Total tagihan ${formatRupiah(totalAmount)} kurang dari minimal bayar QRIS (${formatRupiah(minQris)}). Pilih Tunai.`;
      }
      if (hasDiscount) {
        return `Total tagihan ${formatRupiah(totalAmount)} kurang dari minimal bayar QRIS (${formatRupiah(minQris)}). Hapus promo/voucher dulu.`;
      }
      return `Total tagihan ${formatRupiah(totalAmount)} kurang dari minimal bayar QRIS (${formatRupiah(minQris)}).`;
    }
    return null;
  }, [order, method, totalAmount, minCash, minQris, hasDiscount]);

  const parsedCash = useMemo(() => {
    const trimmed = cashText.trim();
    if (!trimmed) return null;
    const val = parseThousandsInput(trimmed);
    return Number.isFinite(val) ? val : null;
  }, [cashText]);

  const changeAmount = parsedCash !== null ? parsedCash - totalAmount : null;
  const isCashValid =
    parsedCash !== null && parsedCash >= totalAmount && parsedCash <= MAX_CASH_RECEIVED;

  const quickAmounts = useMemo(() => {
    const set = new Set<number>([totalAmount]);
    for (const preset of [20_000, 50_000, 100_000]) {
      if (preset >= totalAmount) set.add(preset);
    }
    if (totalAmount > 100_000) {
      const next50k = Math.ceil(totalAmount / 50_000) * 50_000;
      set.add(next50k);
      set.add(next50k + 50_000);
    }
    return Array.from(set)
      .sort((a, b) => a - b)
      .slice(0, 4);
  }, [totalAmount]);

  if (!order) return null;

  const handleSubmit = async (e?: React.FormEvent) => {
    if (e) e.preventDefault();
    setLocalError(null);

    if (minPaymentError) {
      setLocalError(minPaymentError);
      return;
    }

    if (method === 'CASH') {
      if (parsedCash === null) {
        setLocalError('Masukkan nominal uang tunai yang diterima.');
        return;
      }
      if (parsedCash < totalAmount) {
        setLocalError(`Uang tunai masih kurang ${formatRupiah(totalAmount - parsedCash)}.`);
        return;
      }
      if (parsedCash > MAX_CASH_RECEIVED) {
        setLocalError('Nominal uang tunai terlalu besar.');
        return;
      }
      await onConfirm(order, {
        expected_edit_version: order.edit_version,
        payment_method: 'CASH',
        cash_received: parsedCash,
      });
      return;
    }

    await onConfirm(order, {
      expected_edit_version: order.edit_version,
      payment_method: 'QRIS',
    });
  };

  return (
    <BottomSheet
      open={Boolean(order)}
      onClose={submitting ? () => {} : onClose}
      title={`Pembayaran ${order.order_number}`}
      subtitle={`${order.channel_name}${order.customer_label ? ` • ${order.customer_label}` : ''}`}
      footer={
        <div className="grid grid-cols-2 gap-2.5">
          <button
            type="button"
            disabled={submitting}
            onClick={onClose}
            className="h-11 rounded-xl border border-brand-amber-soft bg-white text-sm font-semibold text-brand-brown hover:bg-brand-cream disabled:opacity-60"
          >
            Batal
          </button>
          <button
            type="button"
            disabled={submitting || Boolean(minPaymentError) || (method === 'CASH' && !isCashValid)}
            onClick={() => void handleSubmit()}
            className="inline-flex h-11 items-center justify-center gap-1.5 rounded-xl bg-emerald-600 px-3 text-sm font-bold text-white shadow-sm hover:bg-emerald-700 disabled:cursor-not-allowed disabled:opacity-50"
          >
            <CheckCircle2 className="h-4 w-4" />
            <span>
              {submitting
                ? 'Memproses...'
                : method === 'CASH'
                  ? 'Konfirmasi Tunai'
                  : 'Konfirmasi QRIS'}
            </span>
          </button>
        </div>
      }
    >
      <form onSubmit={(e) => void handleSubmit(e)} className="space-y-4">
        {/* Total Tagihan */}
        <div className="flex items-center justify-between rounded-2xl border border-brand-amber-soft bg-brand-cream px-4 py-3">
          <span className="text-xs font-semibold text-brand-brown/75">Total Tagihan</span>
          <span className="text-xl font-extrabold text-brand-brown tabular-nums">
            {formatRupiah(totalAmount)}
          </span>
        </div>

        {/* Method Selector */}
        <div className="grid grid-cols-2 gap-2" role="radiogroup" aria-label="Metode Pembayaran">
          <button
            type="button"
            role="radio"
            aria-checked={method === 'CASH'}
            onClick={() => {
              setMethod('CASH');
              setLocalError(null);
            }}
            className={`flex h-12 items-center justify-center gap-2 rounded-xl border-2 text-sm font-bold transition ${
              method === 'CASH'
                ? 'border-emerald-600 bg-emerald-50 text-emerald-800 shadow-sm'
                : 'border-brand-amber-soft bg-white text-brand-brown/75 hover:bg-brand-cream/60'
            }`}
          >
            <Banknote className="h-4 w-4" />
            <span>Tunai (Cash)</span>
          </button>

          <button
            type="button"
            role="radio"
            aria-checked={method === 'QRIS'}
            onClick={() => {
              setMethod('QRIS');
              setLocalError(null);
            }}
            className={`flex h-12 items-center justify-center gap-2 rounded-xl border-2 text-sm font-bold transition ${
              method === 'QRIS'
                ? 'border-sky-600 bg-sky-50 text-sky-900 shadow-sm'
                : 'border-brand-amber-soft bg-white text-brand-brown/75 hover:bg-brand-cream/60'
            }`}
          >
            <QrCode className="h-4 w-4" />
            <span>QRIS</span>
          </button>
        </div>

        {method === 'CASH' ? (
          <div className="space-y-3">
            <div>
              <label
                htmlFor={cashInputId}
                className="mb-1.5 block text-xs font-semibold text-brand-brown/85"
              >
                Uang Tunai Diterima (Rp)
              </label>
              <div className="relative">
                <span className="pointer-events-none absolute left-3.5 top-1/2 -translate-y-1/2 text-sm font-bold text-brand-brown/60">
                  Rp
                </span>
                <input
                  id={cashInputId}
                  type="text"
                  inputMode="numeric"
                  value={cashText}
                  onChange={(e) => {
                    const digits = e.target.value.replace(/\D/g, '');
                    setCashText(digits === '' ? '' : formatThousandsInput(digits));
                    setLocalError(null);
                  }}
                  placeholder="0"
                  autoFocus
                  className="h-12 w-full rounded-xl border border-brand-amber-soft bg-white pl-10 pr-4 text-right text-lg font-extrabold text-brand-brown tabular-nums focus:border-emerald-600 focus:outline-none focus-visible:ring-2 focus-visible:ring-emerald-600"
                />
              </div>
            </div>

            {/* Quick-tap denomination buttons */}
            <div className="grid grid-cols-2 gap-2 sm:grid-cols-4">
              {quickAmounts.map((amt, idx) => (
                <button
                  key={amt}
                  type="button"
                  onClick={() => {
                    setCashText(amt === 0 ? '0' : formatThousandsInput(String(amt)));
                    setLocalError(null);
                  }}
                  className={`h-10 rounded-xl border px-2 text-xs font-bold tabular-nums transition ${
                    parsedCash === amt
                      ? 'border-emerald-600 bg-emerald-50 text-emerald-800'
                      : 'border-brand-amber-soft bg-brand-cream/60 text-brand-brown hover:bg-brand-cream'
                  }`}
                >
                  {idx === 0 && amt === totalAmount ? 'Uang Pas' : formatRupiah(amt)}
                </button>
              ))}
            </div>

            {/* Live Change Banner */}
            <div
              className={`flex items-center justify-between rounded-xl border px-4 py-3 ${
                changeAmount !== null && changeAmount >= 0
                  ? 'border-emerald-200 bg-emerald-50 text-emerald-900'
                  : 'border-rose-200 bg-rose-50 text-rose-800'
              }`}
            >
              <span className="text-xs font-bold">
                {changeAmount !== null && changeAmount < 0 ? 'Kurang Bayar' : 'Kembalian'}
              </span>
              <span className="text-lg font-extrabold tabular-nums">
                {changeAmount === null
                  ? '—'
                  : changeAmount < 0
                    ? formatRupiah(Math.abs(changeAmount))
                    : formatRupiah(changeAmount)}
              </span>
            </div>
          </div>
        ) : (
          <div className="space-y-2.5 rounded-2xl border border-sky-200 bg-sky-50/70 p-4 text-sky-950">
            <div className="flex items-start gap-2.5">
              <Smartphone className="mt-0.5 h-5 w-5 shrink-0 text-sky-700" />
              <div className="space-y-1 text-xs leading-relaxed">
                <p className="font-bold">Konfirmasi Pembayaran QRIS</p>
                <p className="text-sky-900/85">
                  Pastikan pelanggan telah membayar tepat sebesar{' '}
                  <strong className="tabular-nums">{formatRupiah(totalAmount)}</strong> pada layar
                  HP pelanggan atau notifikasi merchant sebelum menandai lunas.
                </p>
              </div>
            </div>
          </div>
        )}

        {(minPaymentError || localError) && (
          <p
            role="alert"
            className="rounded-xl border border-rose-200 bg-rose-50 px-3 py-2 text-xs font-semibold text-rose-700"
          >
            {minPaymentError ?? localError}
          </p>
        )}
      </form>
    </BottomSheet>
  );
}
