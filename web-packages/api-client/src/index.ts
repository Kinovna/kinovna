// Typed Kinovna API client generated from openapi/openapi.json.
// Handles access/refresh tokens: on 401 it refreshes once (concurrent requests share
// a single refresh) and retries the original request.

import createClient, { type Client, type Middleware } from 'openapi-fetch';
import type { components, paths } from './schema';

export type { paths, components } from './schema';
export type Schemas = components['schemas'];

export interface Tokens {
	access_token: string;
	refresh_token: string;
	device_id: string;
}

/** Where tokens live (localStorage on web, keychain/secure storage elsewhere). */
export interface TokenStore {
	get(): Tokens | null;
	set(tokens: Tokens | null): void;
}

/** RFC 9457 problem returned by the server. `code` is a stable machine code for i18n. */
export class ApiError extends Error {
	readonly status: number;
	readonly code: string;
	readonly detail?: string;
	readonly errors: { field: string; message: string }[];

	constructor(status: number, problem: Partial<Schemas['Problem']> | undefined) {
		super(problem?.detail ?? problem?.title ?? `HTTP ${status}`);
		this.status = status;
		this.code = problem?.code ?? 'unknown';
		this.detail = problem?.detail ?? undefined;
		this.errors = problem?.errors ?? [];
	}

	/** Message for a form field, if the server reported one. */
	field(name: string): string | undefined {
		return this.errors.find((e) => e.field === name)?.message;
	}
}

export interface ApiOptions {
	/** Server origin, empty string for same origin. */
	baseUrl: string;
	store: TokenStore;
	/** Called when the session can no longer be refreshed. */
	onSessionLost?: () => void;
	/** App version reported on every token refresh (the server keeps it with the device). */
	appVersion?: string | null;
}

export type KinovnaClient = Client<paths>;

export interface Api {
	client: KinovnaClient;
	store: TokenStore;
	/** Refreshes tokens; concurrent callers share one request. Resolves to false when the session is gone. */
	refresh(): Promise<boolean>;
}

const AUTH_PATHS = ['/api/v1/auth/login', '/api/v1/auth/refresh', '/api/v1/auth/pair/', '/api/v1/setup'];

export function createApi(options: ApiOptions): Api {
	const { store } = options;
	const client = createClient<paths>({ baseUrl: options.baseUrl });
	let refreshing: Promise<boolean> | null = null;
	// clones of requests so they can be retried after a refresh
	const pending = new Map<string, Request>();

	/** Obnova jen v jednom okně naráz (zámek napříč okny); `stale` = token, se kterým požadavek selhal. */
	function doRefresh(): Promise<boolean> {
		const stale = store.get()?.refresh_token;
		const locks = globalThis.navigator?.locks;
		return locks ? locks.request('kinovna.refresh', () => exchange(stale)) : exchange(stale);
	}

	async function exchange(stale: string | undefined): Promise<boolean> {
		const tokens = store.get();
		if (!tokens) return false;
		// jiné okno tokeny mezitím obnovilo: stačí je použít
		if (tokens.refresh_token !== stale) return true;
		const res = await fetch(`${options.baseUrl}/api/v1/auth/refresh`, {
			method: 'POST',
			headers: { 'content-type': 'application/json' },
			body: JSON.stringify({ refresh_token: tokens.refresh_token, app_version: options.appVersion ?? null })
		});
		if (res.status === 401 || res.status === 403) {
			// the server rejected the refresh token (expired, revoked, reused): signed out
			store.set(null);
			options.onSessionLost?.();
			return false;
		}
		// server down or restarting (5xx, proxy 502): keep the tokens, the next request retries
		if (!res.ok) return false;
		const body = (await res.json()) as Tokens;
		store.set({ access_token: body.access_token, refresh_token: body.refresh_token, device_id: body.device_id });
		return true;
	}

	function refresh(): Promise<boolean> {
		refreshing ??= doRefresh().finally(() => {
			refreshing = null;
		});
		return refreshing;
	}

	const auth: Middleware = {
		onRequest({ request, id }) {
			const tokens = store.get();
			if (tokens) request.headers.set('authorization', `Bearer ${tokens.access_token}`);
			if (!AUTH_PATHS.some((p) => new URL(request.url).pathname.startsWith(p))) {
				pending.set(id, request.clone());
			}
			return request;
		},
		async onResponse({ response, id }) {
			const original = pending.get(id);
			pending.delete(id);
			if (response.status !== 401 || !original || !store.get()) return response;
			if (!(await refresh())) return response;
			const retry = new Request(original);
			retry.headers.set('authorization', `Bearer ${store.get()!.access_token}`);
			return fetch(retry);
		},
		onError({ id }) {
			pending.delete(id);
		}
	};
	client.use(auth);
	return { client, store, refresh };
}

/** Unwraps an openapi-fetch result: returns data or throws `ApiError`. */
export async function unwrap<R extends { data?: unknown; error?: unknown; response: Response }>(
	promise: Promise<R>
): Promise<Exclude<R['data'], undefined>> {
	const { data, error, response } = await promise;
	if (!response.ok) throw new ApiError(response.status, error as Partial<Schemas['Problem']>);
	return data as Exclude<R['data'], undefined>;
}
