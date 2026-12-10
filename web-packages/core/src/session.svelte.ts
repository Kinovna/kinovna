// Signed-in user and API access shared by all web-based clients.

import { ApiError, createApi, unwrap, type Api, type Schemas, type TokenStore, type Tokens } from '@kinovna/api-client';
import { EventStream } from './events.svelte';
import { setLocale } from './i18n.svelte';
import { appVersion as desktopAppVersion } from './platform';

const STORAGE_KEY = 'kinovna.tokens';

export const localTokenStore: TokenStore = {
	get() {
		const raw = globalThis.localStorage?.getItem(STORAGE_KEY);
		return raw ? (JSON.parse(raw) as Tokens) : null;
	},
	set(tokens) {
		if (tokens) localStorage.setItem(STORAGE_KEY, JSON.stringify(tokens));
		else localStorage.removeItem(STORAGE_KEY);
	}
};

/** Administrator's session set aside while signed in as another user. */
const IMPERSONATOR_KEY = 'kinovna.impersonator';

interface Impersonator {
	tokens: Tokens;
	username: string;
}

function readImpersonator(): Impersonator | null {
	const raw = globalThis.localStorage?.getItem(IMPERSONATOR_KEY);
	return raw ? (JSON.parse(raw) as Impersonator) : null;
}

function forgetImpersonator() {
	globalThis.localStorage?.removeItem(IMPERSONATOR_KEY);
}

export type User = Schemas['UserDto'];
export type Platform = Schemas['Platform'];

/** How often the permissions are reloaded when returning to the window. */
const RECHECK_MS = 30_000;

export class Session {
	readonly api: Api;
	/** Live server events; open while signed in. */
	readonly events: EventStream;
	user = $state<User | null>(null);
	deviceId = $state<string | null>(null);
	/** `null` until the first check finished. */
	needsSetup = $state<boolean | null>(null);
	serverName = $state('Kinovna');
	/** Server default language (used when the user has not chosen one, and before sign-in). */
	defaultLanguage = $state('en');
	isAdmin = $derived(this.user?.role === 'admin');
	/** Concrete permissions of the signed-in user (core and plugins). */
	permissions = $state.raw<string[]>([]);
	/** Display name of the user's role. */
	roleName = $state('');
	/** Access (subscription) of the user; `null` = unlimited. */
	access = $state.raw<Schemas['AccessDto'] | null>(null);
	/** Administrator signed in as this user (`null` = a normal session). */
	impersonator = $state<string | null>(readImpersonator()?.username ?? null);

	/** `appVersion`: version of the app, reported to the server with every token refresh. */
	constructor(baseUrl: string, store: TokenStore = localTokenStore, appVersion: string | null = desktopAppVersion()) {
		this.api = createApi({ baseUrl, store, appVersion, onSessionLost: () => this.clear() });
		this.events = new EventStream(baseUrl, this.api);
		// an admin may have changed the role in the meantime: on returning to the window the permissions (menu) are reloaded
		if (typeof document !== 'undefined') {
			document.addEventListener('visibilitychange', () => {
				if (document.visibilityState === 'visible') this.#recheck();
			});
		}
	}

	#checkedAt = 0;

	/** Fresh permissions and role, at most once per {@link RECHECK_MS}. */
	#recheck() {
		if (!this.user || Date.now() - this.#checkedAt < RECHECK_MS) return;
		this.#checkedAt = Date.now();
		void this.refresh().catch(() => {});
	}

	get client() {
		return this.api.client;
	}

	#initialized: Promise<void> | null = null;

	/** Checks setup state and restores the user from stored tokens (once). */
	init(): Promise<void> {
		this.#initialized ??= this.#init().catch((error) => {
			this.#initialized = null;
			throw error;
		});
		return this.#initialized;
	}

	async #init(): Promise<void> {
		const status = await unwrap(this.client.GET('/api/v1/setup'));
		this.needsSetup = status.needs_setup;
		this.serverName = status.server_name;
		this.defaultLanguage = status.language;
		setLocale(status.language);
		if (!status.needs_setup && this.api.store.get()) {
			try {
				this.#applyMe(await unwrap(this.client.GET('/api/v1/me')));
				this.events.start();
			} catch (error) {
				// only a rejected session signs out; an unreachable server keeps the tokens and
				// the caller shows "server not available" and retries
				if (error instanceof ApiError && (error.status === 401 || error.status === 403)) this.clear();
				else throw error;
			}
		}
	}

	/** Has the user the permission? */
	can(permission: string): boolean {
		return this.permissions.includes(permission);
	}

	/** Has the user at least one of the permissions? */
	canAny(permissions: readonly string[]): boolean {
		return permissions.some((p) => this.can(p));
	}

	/** Reloads the user, role and permissions (after sign-in or a role change). */
	async refresh(): Promise<void> {
		this.#applyMe(await unwrap(this.client.GET('/api/v1/me')));
	}

	#applyMe(me: Schemas['Me']) {
		this.#checkedAt = Date.now();
		this.user = me.user;
		this.deviceId = me.device_id;
		this.permissions = me.permissions;
		this.roleName = me.role_name;
		this.access = me.access ?? null;
		setLocale(me.language);
	}

	/** Stores tokens from login, setup or pairing. */
	accept(tokens: Schemas['TokenResponse']) {
		this.api.store.set({
			access_token: tokens.access_token,
			refresh_token: tokens.refresh_token,
			device_id: tokens.device_id
		});
		this.user = tokens.user;
		this.deviceId = tokens.device_id;
		this.needsSetup = false;
		setLocale(tokens.user.language ?? this.defaultLanguage);
		this.events.start();
		// role and permissions are not part of the tokens
		void this.refresh().catch(() => {});
	}

	/** Changes the interface and metadata language (`null` = server default). */
	async setLanguage(language: string | null): Promise<void> {
		this.#applyMe(await unwrap(this.client.PUT('/api/v1/me/language', { body: { language } })));
	}

	async login(username: string, password: string, device: Schemas['DeviceInfo']): Promise<void> {
		this.accept(await unwrap(this.client.POST('/api/v1/auth/login', { body: { username, password, device } })));
		await this.refresh();
	}

	/**
	 * Creates an account (invitation link or open registration). An active account is signed in right away;
	 * `pending` = it waits for an administrator's approval.
	 */
	async register(
		username: string,
		password: string,
		invite: string | null,
		device: Schemas['DeviceInfo']
	): Promise<'active' | 'pending'> {
		const res = await unwrap(this.client.POST('/api/v1/auth/register', { body: { username, password, invite, device } }));
		if (res.status === 'pending') return 'pending';
		this.accept(res);
		await this.refresh();
		return 'active';
	}

	/** Switches this device to another profile of the account (new tokens of the profile). */
	async switchProfile(profileId: string): Promise<void> {
		const tokens = await unwrap(this.client.POST('/api/v1/profiles/{id}/switch', { params: { path: { id: profileId } } }));
		this.events.stop();
		this.accept(tokens);
		await this.refresh();
	}

	/** Signs in as another user; the administrator's session is kept for {@link stopImpersonating}. */
	async impersonate(userId: string, device: Schemas['DeviceInfo']): Promise<void> {
		const admin = this.api.store.get();
		if (!admin || !this.user) throw new Error('not signed in');
		const tokens = await unwrap(
			this.client.POST('/api/v1/admin/users/{id}/impersonate', { params: { path: { id: userId } }, body: { device } })
		);
		const saved: Impersonator = { tokens: admin, username: this.user.username };
		localStorage.setItem(IMPERSONATOR_KEY, JSON.stringify(saved));
		this.impersonator = saved.username;
		this.events.stop();
		this.accept(tokens);
		await this.refresh();
	}

	/** Back to the administrator: removes the user's temporary device and restores the admin session. */
	async stopImpersonating(): Promise<void> {
		const saved = readImpersonator();
		// a temporary device does not stay with the user (deleting it also signs it out)
		const deviceId = this.deviceId ?? this.api.store.get()?.device_id;
		if (deviceId) {
			await this.client.DELETE('/api/v1/devices/{id}', { params: { path: { id: deviceId } } }).catch(() => {});
		}
		forgetImpersonator();
		this.impersonator = null;
		if (!saved) {
			this.clear();
			return;
		}
		this.events.stop();
		this.api.store.set(saved.tokens);
		try {
			await this.refresh();
			this.events.start();
		} catch {
			this.clear();
		}
	}

	async logout(): Promise<void> {
		if (this.impersonator) return this.stopImpersonating();
		try {
			await this.client.POST('/api/v1/auth/logout');
		} finally {
			this.clear();
		}
	}

	clear() {
		forgetImpersonator();
		this.impersonator = null;
		this.events.stop();
		this.api.store.set(null);
		this.user = null;
		this.deviceId = null;
		this.permissions = [];
		this.roleName = '';
		this.access = null;
		setLocale(this.defaultLanguage);
	}
}
