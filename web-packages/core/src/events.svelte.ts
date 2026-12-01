// Live server events (SSE, `GET /api/v1/events`) shared by all web-based clients.
//
// `EventSource` cannot send the `Authorization` header, so the stream is read with `fetch`.
// Expired tokens are refreshed, dropped connections reconnect with backoff, and after a gap
// (reconnect or server-side overflow) subscribers get a `resync` event to reload their data.

import type { Api } from '@kinovna/api-client';

/** A `DomainEvent` from the server: `kind` plus the IDs of affected objects. */
export interface ServerEvent {
	kind: string;
	id?: string;
	occurred_at?: string;
	user_id?: string | null;
	[field: string]: unknown;
}

type Handler = (event: ServerEvent) => void;

const MAX_BACKOFF_MS = 30_000;

export class EventStream {
	/** `true` while the stream is open. */
	connected = $state(false);
	#api: Api;
	#baseUrl: string;
	#handlers = new Map<Handler, Set<string> | null>();
	#abort: AbortController | null = null;

	constructor(baseUrl: string, api: Api) {
		this.#baseUrl = baseUrl;
		this.#api = api;
	}

	/** Subscribes to event kinds (`null` = all). `resync` is always delivered. Returns unsubscribe. */
	on(kinds: string[] | null, handler: Handler): () => void {
		this.#handlers.set(handler, kinds ? new Set(kinds) : null);
		return () => this.#handlers.delete(handler);
	}

	start() {
		if (this.#abort) return;
		const abort = (this.#abort = new AbortController());
		void this.#run(abort.signal);
	}

	stop() {
		this.#abort?.abort();
		this.#abort = null;
		this.connected = false;
	}

	#emit(event: ServerEvent) {
		for (const [handler, kinds] of this.#handlers) {
			if (event.kind === 'resync' || !kinds || kinds.has(event.kind)) {
				try {
					handler(event);
				} catch (e) {
					console.error('event handler failed', e);
				}
			}
		}
	}

	async #run(signal: AbortSignal) {
		let backoff = 1000;
		let first = true;
		while (!signal.aborted) {
			try {
				const token = this.#api.store.get()?.access_token;
				if (!token) return;
				const res = await fetch(`${this.#baseUrl}/api/v1/events`, {
					headers: { authorization: `Bearer ${token}`, accept: 'text/event-stream' },
					signal
				});
				if (res.status === 401) {
					if (await this.#api.refresh()) continue;
					// signed out: stop; server unavailable (tokens kept): retry with backoff
					if (!this.#api.store.get()) return;
					throw new Error('events: refresh failed');
				}
				if (!res.ok || !res.body) throw new Error(`events: ${res.status}`);
				this.connected = true;
				backoff = 1000;
				// anything may have changed while disconnected
				if (!first) this.#emit({ kind: 'resync' });
				first = false;
				await this.#read(res.body, signal);
			} catch (e) {
				if (signal.aborted) return;
				console.debug('event stream interrupted', e);
			}
			this.connected = false;
			if (signal.aborted) return;
			await new Promise((resolve) => setTimeout(resolve, backoff));
			backoff = Math.min(backoff * 2, MAX_BACKOFF_MS);
		}
	}

	async #read(body: ReadableStream<Uint8Array>, signal: AbortSignal) {
		const reader = body.getReader();
		const decoder = new TextDecoder();
		signal.addEventListener('abort', () => void reader.cancel(), { once: true });
		let buffer = '';
		for (;;) {
			const { value, done } = await reader.read();
			if (done) return;
			buffer += decoder.decode(value, { stream: true }).replace(/\r\n?/g, '\n');
			let end: number;
			while ((end = buffer.indexOf('\n\n')) >= 0) {
				const block = buffer.slice(0, end);
				buffer = buffer.slice(end + 2);
				this.#message(block);
			}
		}
	}

	#message(block: string) {
		let kind = '';
		let data = '';
		for (const line of block.split('\n')) {
			if (line.startsWith('event:')) kind = line.slice(6).trim();
			else if (line.startsWith('data:')) data += line.slice(5).trim();
		}
		// comments (`:`) are keep-alives
		if (!kind) return;
		if (kind === 'resync') {
			this.#emit({ kind });
			return;
		}
		try {
			this.#emit({ ...(JSON.parse(data) as ServerEvent), kind });
		} catch {
			// malformed message: ignore
		}
	}
}
