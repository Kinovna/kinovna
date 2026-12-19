<script lang="ts">
	import ProfileAvatar from '#lib/components/ProfileAvatar.svelte';
	import { session } from '#lib/session.ts';
	import { AGE_LIMITS, PROFILE_COLORS, errorMessage, t, unwrap, type Profile } from '@kinovna/core';
	import { Button, Dialog, SelectField, Switch, TextField, confirm, toast } from '@kinovna/ui';
	import { Check, ImagePlus, Trash2, X } from '@lucide/svelte';

	/** Create or edit an account profile: name, picture or color, and parental lock. */
	let {
		open = $bindable(false),
		profile = null,
		onsaved
	}: {
		open?: boolean;
		/** `null` = new profile. */
		profile?: Profile | null;
		onsaved: () => void;
	} = $props();

	const NO_LIMIT = '';

	// form from the profile on open (props do not change after opening)
	// svelte-ignore state_referenced_locally
	let name = $state(profile?.name ?? '');
	// svelte-ignore state_referenced_locally
	let color = $state(profile?.avatar_color ?? PROFILE_COLORS[0]);
	// svelte-ignore state_referenced_locally
	let maxAge = $state(profile?.restriction.max_age != null ? String(profile.restriction.max_age) : NO_LIMIT);
	// svelte-ignore state_referenced_locally
	let allowUnrated = $state(profile?.restriction.allow_unrated ?? false);
	// svelte-ignore state_referenced_locally
	let blockAdult = $state(profile?.restriction.block_adult ?? true);
	// svelte-ignore state_referenced_locally
	let hideLocked = $state(profile?.restriction.hide_locked ?? true);
	// svelte-ignore state_referenced_locally
	let blockedGenres = $state<string[]>(profile?.restriction.blocked_genres ?? []);
	let busy = $state(false);
	// svelte-ignore state_referenced_locally
	let avatarUrl = $state<string | null>(profile?.avatar_url ?? null);
	/** Picture chosen for a new profile: uploaded right after the profile is created. */
	let pending = $state<File | null>(null);
	/** Preview of the chosen picture; the object URL is released when it changes or the dialog closes. */
	let pendingUrl = $derived(pending ? URL.createObjectURL(pending) : null);
	let uploading = $state(false);

	$effect(() => {
		const url = pendingUrl;
		return () => {
			if (url) URL.revokeObjectURL(url);
		};
	});

	/** After a change of the signed-in profile's own picture the menu shows the new one. */
	async function refreshOwn(id: string) {
		if (id === session.user?.id) await session.refresh();
	}

	async function uploadAvatar(id: string, file: File) {
		const saved = await unwrap(
			session.client.PUT('/api/v1/profiles/{id}/avatar', {
				params: { path: { id } },
				body: file as unknown as number[],
				bodySerializer: (body) => body as unknown as Blob,
				headers: { 'content-type': file.type || 'application/octet-stream' }
			})
		);
		avatarUrl = saved.avatar_url ?? null;
		await refreshOwn(id);
	}

	async function choosePicture(event: Event) {
		const input = event.currentTarget as HTMLInputElement;
		const file = input.files?.[0];
		input.value = '';
		if (!file) return;
		if (!profile) {
			pending = file;
			return;
		}
		uploading = true;
		try {
			await uploadAvatar(profile.id, file);
			toast.success(t('profiles.pictureSaved'));
			onsaved();
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			uploading = false;
		}
	}

	async function removePicture() {
		if (!profile) {
			pending = null;
			return;
		}
		uploading = true;
		try {
			await unwrap(session.client.DELETE('/api/v1/profiles/{id}/avatar', { params: { path: { id: profile.id } } }));
			avatarUrl = null;
			await refreshOwn(profile.id);
			onsaved();
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			uploading = false;
		}
	}

	let owner = $derived(profile?.owner ?? false);
	let ageOptions = $derived([
		{ value: NO_LIMIT, label: t('profiles.noLimit') },
		...AGE_LIMITS.map((age) => ({
			value: String(age),
			label: age === 0 ? t('profiles.ageAll') : t('profiles.ageUpTo', { age })
		}))
	]);
	/** Library genres (in the user's language) and already locked ones that are not in it. */
	const genres = unwrap(session.client.GET('/api/v1/genres', { params: { query: {} } })).then((list) => {
		const names = list.map((g) => g.name);
		return [...names, ...blockedGenres.filter((g) => !names.includes(g))];
	});

	function toggleGenre(genre: string) {
		blockedGenres = blockedGenres.includes(genre) ? blockedGenres.filter((g) => g !== genre) : [...blockedGenres, genre];
	}

	async function save(event: SubmitEvent) {
		event.preventDefault();
		busy = true;
		const restriction = owner
			? undefined
			: {
					max_age: maxAge === NO_LIMIT ? null : Number(maxAge),
					allow_unrated: allowUnrated,
					block_adult: blockAdult,
					hide_locked: hideLocked,
					blocked_genres: blockedGenres
				};
		try {
			if (profile) {
				await unwrap(
					session.client.PUT('/api/v1/profiles/{id}', {
						params: { path: { id: profile.id } },
						body: { name: name.trim(), avatar_color: color, restriction }
					})
				);
				toast.success(t('profiles.saved'));
			} else {
				const created = await unwrap(session.client.POST('/api/v1/profiles', { body: { name: name.trim(), avatar_color: color, restriction } }));
				if (pending) await uploadAvatar(created.id, pending);
				toast.success(t('profiles.created'));
			}
			open = false;
			onsaved();
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			busy = false;
		}
	}

	async function remove() {
		if (!profile) return;
		const ok = await confirm({
			title: t('profiles.delete'),
			message: t('profiles.deleteConfirm', { name: profile.name }),
			confirmLabel: t('profiles.delete'),
			danger: true
		});
		if (!ok) return;
		try {
			await unwrap(session.client.DELETE('/api/v1/profiles/{id}', { params: { path: { id: profile.id } } }));
			toast.success(t('profiles.deleted'));
			open = false;
			onsaved();
		} catch (e) {
			toast.error(errorMessage(e));
		}
	}
</script>

<Dialog bind:open title={profile ? t('profiles.edit') : t('profiles.add')} size="md">
	<form id="profile-form" class="flex flex-col gap-5" onsubmit={save}>
		<div class="flex items-center gap-4">
			<ProfileAvatar profile={{ id: profile?.id ?? 'new', name: name || '?', avatar_color: color, avatar_url: pendingUrl ?? avatarUrl }} size="md" />
			<TextField class="flex-1" label={t('profiles.name')} bind:value={name} maxlength={64} required />
		</div>
		<fieldset class="flex flex-col gap-2">
			<legend class="mb-2 text-sm font-medium text-text">{t('profiles.picture')}</legend>
			<div class="flex flex-wrap items-center gap-2">
				<label
					class={[
						'inline-flex cursor-pointer items-center gap-2 rounded-lg border border-line px-3 py-1.5 text-sm text-text hover:bg-surface-2 focus-within:ring-2 focus-within:ring-accent',
						{ 'pointer-events-none opacity-60': uploading }
					]}
				>
					<ImagePlus size={16} />
					{uploading ? t('common.loading') : t('profiles.pictureUpload')}
					<input type="file" accept="image/jpeg,image/png,image/webp" class="sr-only" disabled={uploading} onchange={choosePicture} />
				</label>
				{#if pendingUrl ?? avatarUrl}
					<Button variant="ghost" size="sm" disabled={uploading} onclick={removePicture}>
						{#snippet icon()}<X size={16} />{/snippet}
						{t('profiles.pictureRemove')}
					</Button>
				{/if}
			</div>
			<p class="text-sm text-muted">{t('profiles.pictureHint')}</p>
		</fieldset>
		<fieldset class="flex flex-col gap-2">
			<legend class="mb-2 text-sm font-medium text-text">{t('profiles.color')}</legend>
			<div class="flex flex-wrap gap-2">
				{#each PROFILE_COLORS as swatch (swatch)}
					<button
						type="button"
						class="flex size-8 items-center justify-center rounded-full text-white ring-offset-2 ring-offset-surface focus-visible:ring-2 focus-visible:ring-accent focus-visible:outline-none"
						style:background-color={swatch}
						aria-label={swatch}
						aria-pressed={color === swatch}
						onclick={() => (color = swatch)}
					>
						{#if color === swatch}<Check size={16} />{/if}
					</button>
				{/each}
			</div>
		</fieldset>
		{#if !owner}
			<fieldset class="flex flex-col gap-4 rounded-xl border border-line p-4">
				<legend class="px-1 text-sm font-medium text-text">{t('profiles.restricted')}</legend>
				<p class="text-sm text-muted">{t('profiles.restrictionHint')}</p>
				<SelectField label={t('profiles.maxAge')} options={ageOptions} bind:value={maxAge} />
				<Switch label={t('profiles.allowUnrated')} hint={t('profiles.allowUnratedHint')} bind:checked={allowUnrated} />
				<Switch label={t('profiles.blockAdult')} bind:checked={blockAdult} />
				<Switch label={t('profiles.hideLocked')} hint={t('profiles.hideLockedHint')} bind:checked={hideLocked} />
				<div class="flex flex-col gap-2">
					<p class="text-sm font-medium text-text">{t('profiles.blockedGenres')}</p>
					{#await genres then list}
						<div class="flex flex-wrap gap-2">
							{#each list as genre (genre)}
								<button
									type="button"
									aria-pressed={blockedGenres.includes(genre)}
									class={[
										'rounded-full border px-3 py-1 text-xs font-medium transition-colors',
										blockedGenres.includes(genre)
											? 'border-accent bg-accent/15 text-accent'
											: 'border-line text-muted hover:border-accent/60 hover:text-text'
									]}
									onclick={() => toggleGenre(genre)}
								>
									{genre}
								</button>
							{/each}
						</div>
					{/await}
				</div>
			</fieldset>
		{/if}
	</form>
	{#snippet actions()}
		{#if profile && !owner}
			<Button variant="danger" class="mr-auto" onclick={remove}>
				<Trash2 size={16} />
				{t('profiles.delete')}
			</Button>
		{/if}
		<Button variant="ghost" onclick={() => (open = false)}>{t('common.cancel')}</Button>
		<Button variant="primary" type="submit" form="profile-form" loading={busy}>{t('common.save')}</Button>
	{/snippet}
</Dialog>
