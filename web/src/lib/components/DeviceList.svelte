<script lang="ts">
	import { session } from '#lib/session.ts';
	import {
		availableUpdate,
		errorMessage,
		isNewerVersion,
		latestClientRelease,
		t,
		unwrap,
		type ClientRelease,
		type Schemas
	} from '@kinovna/core';
	import DeviceItem from '#lib/components/DeviceItem.svelte';
	import { Badge, Button, EmptyState, SelectField, Spinner, TextField, confirm, toast } from '@kinovna/ui';
	import { LogOut, Search } from '@lucide/svelte';

	type Device = Schemas['DeviceDto'];

	/** Devices of the signed-in user, or of everybody (`all`, admin only, with a version summary). */
	let { all = false }: { all?: boolean } = $props();

	let devices = $state.raw<Device[] | null>(null);
	/** `undefined` while loading, `null` when the server could not find out. */
	let release = $state.raw<ClientRelease | null | undefined>(undefined);

	async function load() {
		try {
			devices = await unwrap(all ? session.client.GET('/api/v1/admin/devices') : session.client.GET('/api/v1/devices'));
		} catch (e) {
			toast.error(errorMessage(e));
		}
	}
	load();
	latestClientRelease(session.client).then((r) => (release = r));

	async function signOut(device: Device) {
		const ok = await confirm({ title: t('devices.signOut'), message: t('devices.signOutConfirm', { name: device.name }), danger: true });
		if (!ok) return;
		try {
			const path = { params: { path: { id: device.id } } };
			await unwrap(all ? session.client.DELETE('/api/v1/admin/devices/{id}', path) : session.client.DELETE('/api/v1/devices/{id}', path));
			await load();
		} catch (e) {
			toast.error(errorMessage(e));
		}
	}

	/** Bulk sign-out: the account's devices, all (admin), or own other ones. */
	async function signOutMany(scope: { account: string; name: string } | 'all' | 'others') {
		const message =
			scope === 'all'
				? t('devices.signOutAllConfirm')
				: scope === 'others'
					? t('devices.signOutOthersConfirm')
					: t('devices.signOutAccountConfirm', { name: scope.name });
		const title = scope === 'all' ? t('devices.signOutAll') : scope === 'others' ? t('devices.signOutOthers') : t('devices.signOutAccount');
		if (!(await confirm({ title, message, confirmLabel: title, danger: true }))) return;
		try {
			const { count } = await unwrap(
				scope === 'others'
					? session.client.POST('/api/v1/devices/sign-out-others')
					: session.client.POST('/api/v1/admin/devices/sign-out', { body: { account_id: scope === 'all' ? null : scope.account } })
			);
			toast.success(t('devices.signedOutCount', { count }));
			await load();
		} catch (e) {
			toast.error(errorMessage(e));
		}
	}

	/** A device without activity for more than this many days is inactive. */
	const INACTIVE_DAYS = 30;
	const inactiveBefore = Date.now() - INACTIVE_DAYS * 24 * 3600 * 1000;
	const isInactive = (device: Device) => !device.last_seen_at || Date.parse(device.last_seen_at) < inactiveBefore;

	let query = $state('');
	let account = $state('');
	let platform = $state('');
	let status = $state('');

	/** Accounts with devices (for a profile, the name of the account's main user). */
	let accounts = $derived.by(() => {
		const names = new Map<string, string>();
		for (const device of devices ?? []) {
			if (device.account_id && device.username) names.set(device.account_id, device.username.split(' · ')[0]);
		}
		return [...names].map(([value, label]) => ({ value, label })).sort((a, b) => a.label.localeCompare(b.label));
	});
	let accountOptions = $derived([{ value: '', label: t('devices.allUsers') }, ...accounts]);
	let platformOptions = $derived([
		{ value: '', label: t('devices.allPlatforms') },
		...[...new Set((devices ?? []).map((d) => d.platform))]
			.map((value) => ({ value, label: platformName(value) }))
			.sort((a, b) => a.label.localeCompare(b.label))
	]);
	let statusOptions = $derived([
		{ value: '', label: t('devices.statusAll') },
		{ value: 'active', label: t('devices.statusActive') },
		{ value: 'signedOut', label: t('devices.statusSignedOut') },
		{ value: 'inactive', label: t('devices.statusInactive') },
		{ value: 'outdated', label: t('devices.statusOutdated') }
	]);

	const updateOf = (device: Device) => availableUpdate(release ?? null, device.platform, device.app_version);

	let shown = $derived.by(() => {
		const needle = query.trim().toLowerCase();
		return (devices ?? []).filter((device) => {
			if (account && device.account_id !== account) return false;
			if (platform && device.platform !== platform) return false;
			if (status === 'active' && !device.signed_in) return false;
			if (status === 'signedOut' && device.signed_in) return false;
			if (status === 'inactive' && !isInactive(device)) return false;
			if (status === 'outdated' && !updateOf(device)) return false;
			if (!needle) return true;
			return [device.name, device.username, device.last_ip, device.app_version, platformName(device.platform)].some((v) =>
				v?.toLowerCase().includes(needle)
			);
		});
	});

	const platformName = (platform: string) => (platform === 'web' ? t('devices.browser') : t(`apps.${platform}.title`));

	/** Version tone in the summary: current, older, or not reported. */
	function tone(version: string | null): 'success' | 'danger' | 'neutral' {
		if (!version || !release) return 'neutral';
		return isNewerVersion(release.version, version) ? 'danger' : 'success';
	}

	/** Apps (not browsers) by platform, with the number of devices on each version. */
	const summary = $derived.by(() => {
		const byPlatform = new Map<string, Map<string | null, number>>();
		for (const device of devices ?? []) {
			if (device.platform === 'web') continue;
			const versions = byPlatform.get(device.platform) ?? new Map<string | null, number>();
			versions.set(device.app_version ?? null, (versions.get(device.app_version ?? null) ?? 0) + 1);
			byPlatform.set(device.platform, versions);
		}
		return [...byPlatform]
			.map(([platform, versions]) => ({
				platform,
				versions: [...versions]
					.map(([version, count]) => ({ version, count }))
					.sort((a, b) => (a.version && b.version ? (isNewerVersion(a.version, b.version) ? -1 : 1) : a.version ? -1 : 1))
			}))
			.sort((a, b) => platformName(a.platform).localeCompare(platformName(b.platform)));
	});
</script>

{#if devices === null}
	<div class="flex justify-center py-8 text-accent"><Spinner /></div>
{:else if devices.length === 0}
	<EmptyState title={t('devices.empty')} />
{:else}
	{#if all && summary.length > 0}
		<section class="mb-4 rounded-xl border border-line bg-surface-2/50 p-4">
			<div class="mb-3 flex flex-wrap items-baseline justify-between gap-2">
				<h2 class="font-medium text-text">{t('devices.versions')}</h2>
				{#if release}
					<a class="text-sm text-accent hover:underline" href={release.page_url} target="_blank" rel="noreferrer">
						{t('devices.versionsLatest', { version: release.version })}
					</a>
				{:else if release === null}
					<span class="text-sm text-muted">{t('devices.versionsUnavailable')}</span>
				{/if}
			</div>
			<dl class="grid gap-2 sm:grid-cols-[max-content_1fr] sm:gap-x-6">
				{#each summary as row (row.platform)}
					<dt class="text-sm text-muted">{platformName(row.platform)}</dt>
					<dd class="flex flex-wrap gap-1.5">
						{#each row.versions as v (v.version)}
							<Badge tone={tone(v.version)}>{v.version ?? t('devices.versionUnknown')} × {v.count}</Badge>
						{/each}
					</dd>
				{/each}
			</dl>
		</section>
	{/if}
	{#if all}
		<div class="mb-4 flex flex-col gap-3">
			<div class="grid gap-3 md:grid-cols-[2fr_1fr_1fr_1fr]">
				<div class="relative">
					<Search size={16} class="pointer-events-none absolute top-1/2 left-3 z-10 -translate-y-1/2 text-faint" />
					<TextField class="pl-9" placeholder={t('devices.search')} aria-label={t('devices.search')} bind:value={query} />
				</div>
				<SelectField aria-label={t('devices.owner')} options={accountOptions} bind:value={account} />
				<SelectField aria-label={t('devices.allPlatforms')} options={platformOptions} bind:value={platform} />
				<SelectField aria-label={t('devices.status')} options={statusOptions} bind:value={status} />
			</div>
			<div class="flex flex-wrap items-center gap-2">
				<span class="mr-auto text-sm text-muted">{t('devices.shown', { shown: shown.length, total: devices.length })}</span>
				{#if account}
					{@const name = accounts.find((a) => a.value === account)?.label ?? ''}
					<Button size="sm" variant="danger" onclick={() => signOutMany({ account, name })}>
						{#snippet icon()}<LogOut size={16} />{/snippet}
						{t('devices.signOutAccount')}
					</Button>
				{/if}
				<Button size="sm" variant="danger" onclick={() => signOutMany('all')}>
					{#snippet icon()}<LogOut size={16} />{/snippet}
					{t('devices.signOutAll')}
				</Button>
			</div>
		</div>
	{:else if devices.length > 1}
		<div class="mb-2 flex justify-end">
			<Button size="sm" variant="ghost" onclick={() => signOutMany('others')}>
				{#snippet icon()}<LogOut size={16} />{/snippet}
				{t('devices.signOutOthers')}
			</Button>
		</div>
	{/if}
	{#if shown.length === 0}
		<EmptyState title={t('devices.noMatch')} />
	{:else}
		<ul class="flex flex-col divide-y divide-line">
			{#each shown as device (device.id)}
				<DeviceItem
					{device}
					platform={platformName(device.platform)}
					update={updateOf(device)}
					inactive={isInactive(device)}
					onsignout={() => signOut(device)}
				/>
			{/each}
		</ul>
	{/if}
{/if}
