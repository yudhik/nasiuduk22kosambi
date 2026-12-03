import { ChevronLeft, ChevronRight } from 'lucide-react';

interface PaginationBarProps {
  page: number;
  totalPages: number;
  total: number;
  limit: number;
  loading?: boolean;
  onPageChange: (nextPage: number) => void;
  className?: string;
}

export function PaginationBar({
  page,
  totalPages,
  total,
  limit,
  loading = false,
  onPageChange,
  className = '',
}: PaginationBarProps) {
  if (total <= 0) return null;

  const safeTotalPages = Math.max(1, totalPages);
  const safePage = Math.min(Math.max(1, page), safeTotalPages);
  const start = (safePage - 1) * limit + 1;
  const end = Math.min(safePage * limit, total);

  return (
    <div
      className={`flex flex-col items-center justify-center gap-2.5 border-t border-slate-200/80 bg-slate-50/70 px-4 py-3 text-xs sm:flex-row sm:justify-between sm:py-2.5 ${className}`}
    >
      <p className="text-center text-slate-600 tabular-nums sm:text-left">
        Menampilkan <strong className="font-bold text-slate-900">{start}–{end}</strong> dari{' '}
        <strong className="font-bold text-slate-900">{total}</strong> data
      </p>

      <div className="flex items-center justify-center gap-2">
        <button
          type="button"
          onClick={() => onPageChange(safePage - 1)}
          disabled={loading || safePage <= 1}
          aria-label="Halaman sebelumnya"
          className="inline-flex min-h-[44px] items-center justify-center gap-1 whitespace-nowrap rounded-xl border border-slate-200 bg-white px-3 text-xs font-bold text-slate-700 transition hover:bg-slate-100 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange disabled:cursor-not-allowed disabled:opacity-45 sm:min-h-[36px] sm:px-2.5"
        >
          <ChevronLeft className="h-3.5 w-3.5 shrink-0" />
          <span>Sebelumnya</span>
        </button>

        <span className="whitespace-nowrap px-1.5 text-center text-xs font-bold text-slate-700 tabular-nums">
          Hal {safePage} / {safeTotalPages}
        </span>

        <button
          type="button"
          onClick={() => onPageChange(safePage + 1)}
          disabled={loading || safePage >= safeTotalPages}
          aria-label="Halaman berikutnya"
          className="inline-flex min-h-[44px] items-center justify-center gap-1 whitespace-nowrap rounded-xl border border-slate-200 bg-white px-3 text-xs font-bold text-slate-700 transition hover:bg-slate-100 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-brand-orange disabled:cursor-not-allowed disabled:opacity-45 sm:min-h-[36px] sm:px-2.5"
        >
          <span>Berikutnya</span>
          <ChevronRight className="h-3.5 w-3.5 shrink-0" />
        </button>
      </div>
    </div>
  );
}
