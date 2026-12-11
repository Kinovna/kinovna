<script lang="ts">
	import Logo from '#lib/components/Logo.svelte';
	import ProfileAvatar from '#lib/components/ProfileAvatar.svelte';
	import { safeNext } from '#lib/navigation.ts';
	import { session } from '#lib/session.ts';
	import { errorMessage, loadProfiles, t, type Profile } from '@kinovna/core';
	import { Spinner, toast } from '@kinovna/ui';
	import { Settings } from '@lucide/svelte';
	import { goto } from '$app/navigation';
	import { page } from '$app/state';

	/** "Who's watching?": account profile choice on app start, after sign-in or from the menu. */
	const profiles = loadProfiles(session.client);
	let switching = $state<string | null>(null);

	async function choose(profile: Profile, currentId: string) {
		if (switching) return;
		switching = profile.id;
		try {
			if (profile.id !== currentId) await session.switchProfile(profile.id);
			await goto(safeNext(page.url.searchParams.get('next')), { replace: true, invalidateAll: true });
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			switching = null;
		}
	}
</script>

<svelte:head><title>{t('profiles.whoIsWatching')} · {session.serverName}</title></svelte:head>

<main class="flex min-h-screen flex-col items-center justify-center gap-12 px-4 py-12">
	<Logo size="lg" />
	<h1 class="text-3xl font-semibold text-text md:text-4xl">{t('profiles.whoIsWatching')}</h1>
	{#await profiles}
		<Spinner />
	{:then data}
		<ul class="flex flex-wrap justify-center gap-8">
			{#each data.profiles as profile (profile.id)}
				<li>
					<button
						class="group flex w-32 flex-col items-center gap-3 rounded-2xl p-2 outline-none focus-visible:ring-2 focus-visible:ring-accent disabled:opacity-60"
						disabled={switching !== null}
						onclick={() => choose(profile, data.current_id)}
					>
						<span
							class={[
								'rounded-full ring-offset-4 ring-offset-bg transition-all group-hover:scale-105 group-hover:ring-2 group-hover:ring-accent',
								{ 'ring-2 ring-accent/60': profile.id === data.current_id }
							]}
						>
							<ProfileAvatar {profile} size="xl" />
						</span>
						<span class="max-w-full truncate text-base font-medium text-muted group-hover:text-text">{profile.name}</span>
						{#if switching === profile.id}<Spinner />{/if}
					</button>
				</li>
			{/each}
		</ul>
		{#if data.can_manage}
			<a
				href="/profile#profiles"
				class="flex items-center gap-2 rounded-lg border border-line px-4 py-2 text-sm text-muted hover:border-accent/60 hover:text-text"
			>
				<Settings size={16} />
				{t('profiles.manage')}
			</a>
		{/if}
	{:catch e}
		<p class="text-danger" role="alert">{errorMessage(e)}</p>
	{/await}
</main>
