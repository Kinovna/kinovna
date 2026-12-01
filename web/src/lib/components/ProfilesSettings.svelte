<script lang="ts">
	import ProfileAvatar from '#lib/components/ProfileAvatar.svelte';
	import ProfileDialog from '#lib/components/ProfileDialog.svelte';
	import { session } from '#lib/session.ts';
	import { errorMessage, loadProfiles, t, unwrap, type Profile, type Profiles } from '@kinovna/core';
	import { Badge, Button, Card, PinPad, TextField, toast } from '@kinovna/ui';
	import { KeyRound, Pencil, Plus } from '@lucide/svelte';

	/** Account profiles and the parental lock PIN (managed by the account's main user). */
	let data = $state.raw<Profiles | null>(null);
	let editing = $state<Profile | null>(null);
	let dialogOpen = $state(false);
	let pinOpen = $state(false);
	let pin = $state('');
	let password = $state('');
	let pinBusy = $state(false);
	/** Removing the PIN awaits the password. */
	let removing = $state(false);

	async function load() {
		try {
			data = await loadProfiles(session.client);
		} catch (e) {
			toast.error(errorMessage(e));
		}
	}
	void load();

	function edit(profile: Profile | null) {
		editing = profile;
		dialogOpen = true;
	}

	async function savePin(newPin: string | null) {
		pinBusy = true;
		try {
			await unwrap(session.client.PUT('/api/v1/profiles/pin', { body: { pin: newPin, password } }));
			toast.success(newPin ? t('profiles.pinSaved') : t('profiles.pinRemoved'));
			pinOpen = false;
			pin = '';
			password = '';
			await load();
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			pinBusy = false;
		}
	}
</script>

{#if data?.can_manage}
	<div id="profiles" class="grid scroll-mt-8 gap-6 lg:grid-cols-2">
		<Card title={t('profiles.title')} description={t('profiles.description')}>
			{#snippet actions()}
				<Button size="sm" onclick={() => edit(null)}>
					<Plus size={16} />
					{t('profiles.add')}
				</Button>
			{/snippet}
			<ul class="flex flex-col divide-y divide-line">
				{#each data.profiles as profile (profile.id)}
					<li class="flex items-center gap-3 py-3">
						<ProfileAvatar {profile} />
						<div class="min-w-0 flex-1">
							<p class="truncate font-medium text-text">{profile.name}</p>
							<div class="mt-1 flex flex-wrap gap-1.5">
								{#if profile.owner}<Badge>{t('profiles.owner')}</Badge>{/if}
								{#if profile.restricted}<Badge tone="accent">{t('profiles.restricted')}</Badge>{/if}
							</div>
						</div>
						<Button variant="ghost" size="sm" aria-label={t('profiles.edit')} onclick={() => edit(profile)}>
							<Pencil size={16} />
						</Button>
					</li>
				{/each}
			</ul>
		</Card>
		<Card title={t('profiles.pinTitle')} description={t('profiles.pinHint')}>
			<div class="flex flex-col gap-4">
				<p class={['flex items-center gap-2 text-sm', data.has_pin ? 'text-success' : 'text-muted']}>
					<KeyRound size={16} />
					{data.has_pin ? t('profiles.pinSet') : t('profiles.pinNotSet')}
				</p>
				{#if pinOpen}
					<form
						class="flex flex-col items-center gap-4"
						onsubmit={(e) => {
							e.preventDefault();
							void savePin(pin);
						}}
					>
						<p class="text-sm font-medium text-text">{t('profiles.newPin')}</p>
						<PinPad bind:value={pin} disabled={pinBusy} />
						<TextField
							class="w-full"
							label={t('profiles.password')}
							type="password"
							autocomplete="current-password"
							bind:value={password}
							required
						/>
						<div class="flex w-full justify-end gap-2">
							<Button variant="ghost" onclick={() => (pinOpen = false)}>{t('common.cancel')}</Button>
							<Button variant="primary" type="submit" loading={pinBusy} disabled={pin.length < 4 || !password}>
								{t('common.save')}
							</Button>
						</div>
					</form>
				{:else}
					<div class="flex flex-wrap gap-2">
						<Button onclick={() => (pinOpen = true)}>{data.has_pin ? t('profiles.changePin') : t('profiles.setPin')}</Button>
						{#if data.has_pin}
							<Button
								variant="danger"
								onclick={() => {
									pinOpen = false;
									removing = true;
								}}
							>
								{t('profiles.removePin')}
							</Button>
						{/if}
					</div>
				{/if}
				{#if removing && !pinOpen}
					<form
						class="flex flex-col gap-3"
						onsubmit={(e) => {
							e.preventDefault();
							void savePin(null).then(() => (removing = false));
						}}
					>
						<TextField label={t('profiles.password')} type="password" autocomplete="current-password" bind:value={password} required />
						<div class="flex justify-end gap-2">
							<Button variant="ghost" onclick={() => (removing = false)}>{t('common.cancel')}</Button>
							<Button variant="danger" type="submit" loading={pinBusy} disabled={!password}>{t('profiles.removePin')}</Button>
						</div>
					</form>
				{/if}
			</div>
		</Card>
	</div>
	{#if dialogOpen}
		<ProfileDialog bind:open={dialogOpen} profile={editing} onsaved={load} />
	{/if}
{/if}
