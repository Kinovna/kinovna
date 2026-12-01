// Notifications of the signed-in user (the bell). New ones arrive live (`notification_created`),
// after a connection loss (`resync`) the list is reloaded.

import { unwrap, type Schemas } from '@kinovna/api-client';
import type { Session } from './session.svelte';

export type Notification = Schemas['NotificationDto'];

export class Notifications {
	items = $state.raw<Notification[]>([]);
	unread = $state(0);
	/** `true` after the first load. */
	loaded = $state(false);
	#session: Session;
	#generation = 0;

	/** `onnew` receives every newly arrived notification (e.g. for a toast). */
	constructor(session: Session, onnew?: (notification: Notification) => void) {
		this.#session = session;
		session.events.on(['notification_created'], async (event) => {
			const known = new Set(this.items.map((n) => n.id));
			try {
				await this.load();
			} catch {
				return;
			}
			if (event.kind !== 'notification_created' || !onnew) return;
			const fresh = this.items.find((n) => n.id === event.notification_id && !known.has(n.id));
			if (fresh) onnew(fresh);
		});
	}

	get #client() {
		return this.#session.client;
	}

	async load() {
		if (!this.#session.user) return;
		const generation = ++this.#generation;
		const list = await unwrap(this.#client.GET('/api/v1/me/notifications', { params: { query: { limit: 50 } } }));
		// an older response does not overwrite a newer one
		if (generation !== this.#generation) return;
		this.items = list.items;
		this.unread = list.unread;
		this.loaded = true;
	}

	async markRead(notification: Notification) {
		if (notification.read) return;
		this.#set(notification.id, { read: true });
		this.unread = Math.max(0, this.unread - 1);
		await unwrap(this.#client.POST('/api/v1/me/notifications/{id}/read', { params: { path: { id: notification.id } } }));
	}

	async readAll() {
		this.items = this.items.map((n) => ({ ...n, read: true }));
		this.unread = 0;
		await unwrap(this.#client.POST('/api/v1/me/notifications/read'));
	}

	async remove(notification: Notification) {
		this.items = this.items.filter((n) => n.id !== notification.id);
		if (!notification.read) this.unread = Math.max(0, this.unread - 1);
		await unwrap(this.#client.DELETE('/api/v1/me/notifications/{id}', { params: { path: { id: notification.id } } }));
	}

	async clear() {
		this.items = [];
		this.unread = 0;
		await unwrap(this.#client.DELETE('/api/v1/me/notifications'));
	}

	#set(id: string, change: Partial<Notification>) {
		this.items = this.items.map((n) => (n.id === id ? { ...n, ...change } : n));
	}
}
