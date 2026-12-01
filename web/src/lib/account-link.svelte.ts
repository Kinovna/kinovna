import { session } from '#lib/session.ts';
import { unwrap, type Schemas } from '@kinovna/core';

type Status = Schemas['AccountStatusDto'];

/** Account of the signed-in user at a plugin's service (sign-in with a code, e.g. Trakt). */
export class AccountLink {
	status = $state.raw<Status | null>(null);
	readonly group: string;

	constructor(group: string) {
		this.group = group;
	}

	get connected() {
		return this.status?.state === 'connected';
	}

	private get path() {
		return { params: { path: { group: this.group } } };
	}

	async load() {
		this.status = await unwrap(session.client.GET('/api/v1/me/integrations/{group}/account', this.path));
	}

	start() {
		return unwrap(session.client.POST('/api/v1/me/integrations/{group}/account', this.path));
	}

	async poll() {
		this.status = await unwrap(session.client.POST('/api/v1/me/integrations/{group}/account/poll', this.path));
		return this.status;
	}
}
