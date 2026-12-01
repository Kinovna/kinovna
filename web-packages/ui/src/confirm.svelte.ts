// Promise-based confirmation dialog (replacement for window.confirm), rendered by <DialogHost>.

export interface ConfirmOptions {
	title: string;
	message: string;
	confirmLabel?: string;
	danger?: boolean;
}

interface Pending extends ConfirmOptions {
	resolve: (value: boolean) => void;
}

class ConfirmState {
	current = $state<Pending | null>(null);

	ask(options: ConfirmOptions): Promise<boolean> {
		this.current?.resolve(false);
		return new Promise((resolve) => {
			this.current = { ...options, resolve };
		});
	}

	answer(value: boolean) {
		this.current?.resolve(value);
		this.current = null;
	}
}

export const confirmState = new ConfirmState();

/** Asks the user to confirm an action. Resolves to `true` when confirmed. */
export function confirm(options: ConfirmOptions): Promise<boolean> {
	return confirmState.ask(options);
}
