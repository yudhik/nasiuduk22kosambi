import type { UserRole } from '../types';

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
