// Non-blocking notifications rendered by <DialogHost>.

import { untrack } from 'svelte';

export type ToastKind = 'success' | 'error' | 'info';

export interface Toast {
	id: number;
	kind: ToastKind;
	message: string;
}

class Toasts {
	items = $state<Toast[]>([]);
	#next = 1;

	show(kind: ToastKind, message: string, timeout = kind === 'error' ? 7000 : 4000) {
		const id = this.#next++;
		// untrack: showing a toast from an effect or attachment must not make it depend on the
		// toast list (it would re-run on every toast)
		untrack(() => this.items.push({ id, kind, message }));
		setTimeout(() => this.dismiss(id), timeout);
	}

	dismiss(id: number) {
		this.items = this.items.filter((t) => t.id !== id);
	}
}

export const toasts = new Toasts();

export const toast = {
	success: (message: string) => toasts.show('success', message),
	error: (message: string) => toasts.show('error', message),
	info: (message: string) => toasts.show('info', message)
};
