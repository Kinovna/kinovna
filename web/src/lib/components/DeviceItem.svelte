<script lang="ts">
	import { formatDateTime, t, type ClientRelease, type Schemas } from '@kinovna/core';
	import { Badge, Button } from '@kinovna/ui';
	import { LogOut, Monitor, Smartphone, Tv } from '@lucide/svelte';

	type Device = Schemas['DeviceDto'];

	/** One device: what it is, whose it is, how and when it signed in and where it was last seen. */
	let {
		device,
		platform,
		update,
		inactive,
		onsignout
	}: {
		device: Device;
		/** Readable platform name. */
		platform: string;
		/** Newer app release, if any. */
		update: ClientRelease | null;
		/** Inactive for a long time. */
		inactive: boolean;
		onsignout: () => void;
	} = $props();

	const TV = ['webos', 'tizen', 'tvos', 'androidtv'];
	const MOBILE = ['ios', 'android'];

	let origin = $derived(device.origin ? t(`devices.origin.${device.origin}`) : null);
</script>

<li class="flex items-center gap-4 py-3">
	<div class={['rounded-xl bg-surface-2 p-2.5', device.signed_in ? 'text-muted' : 'text-faint']}>
		{#if TV.includes(device.platform)}<Tv size={20} />{:else if MOBILE.includes(device.platform)}<Smartphone size={20} />{:else}<Monitor size={20} />{/if}
	</div>
	<div class="min-w-0 flex-1">
		<p class="flex flex-wrap items-center gap-2 font-medium text-text">
			{device.name}
			{#if device.current}<Badge tone="success">{t('devices.current')}</Badge>{/if}
			{#if !device.signed_in}<span title={t('devices.signedOutHint')}><Badge>{t('devices.signedOutBadge')}</Badge></span>{/if}
			{#if inactive}<Badge>{t('devices.inactiveBadge')}</Badge>{/if}
			{#if update}<Badge tone="danger">{t('devices.outdated', { version: update.version })}</Badge>{/if}
		</p>
		<p class="text-sm text-muted">
			{platform}
			{#if device.app_version}· {t('devices.version', { version: device.app_version })}{/if}
			{#if device.username}· <span class="text-text">{device.username}</span>{/if}
		</p>
		<p class="text-xs text-faint">
			{device.created_at ? t('devices.created', { date: formatDateTime(device.created_at) }) : t('devices.createdUnknown')}
			{#if origin}({origin}){/if}
			· {t('devices.lastSeen')}: {formatDateTime(device.last_seen_at)}
			{#if device.last_ip}· {t('devices.ip', { ip: device.last_ip })}{/if}
		</p>
	</div>
	{#if !device.current}
		<Button size="sm" variant="ghost" onclick={onsignout}>
			{#snippet icon()}<LogOut size={16} />{/snippet}
			{t('devices.signOut')}
		</Button>
	{/if}
</li>
