<script lang="ts">
	import { session } from '#lib/session.ts';
	import { errorMessage, t, unwrap, type Schemas } from '@kinovna/core';
	import { Button, SelectField, Spinner, toast } from '@kinovna/ui';
	import LanguageListField from './LanguageListField.svelte';

	/** User's default audio and subtitle languages; apply in all apps (the server picks tracks). */
	type Prefs = Schemas['TrackPreferences'];
	type Mode = Schemas['SubtitleMode'];

	let prefs = $state<Prefs | null>(null);
	let saving = $state(false);

	const MODES: Mode[] = ['off', 'forced', 'foreign', 'always'];
	let modeOptions = $derived(MODES.map((mode) => ({ value: mode, label: t(`tracks.mode.${mode}`) })));
	let uiLanguage = $derived(t(`languages.${session.user?.language ?? session.defaultLanguage}`));

	async function load() {
		try {
			prefs = await unwrap(session.client.GET('/api/v1/me/track-preferences'));
		} catch (e) {
			toast.error(errorMessage(e));
		}
	}

	function init(_node: HTMLElement) {
		void load();
	}

	async function save() {
		if (!prefs) return;
		saving = true;
		try {
			prefs = await unwrap(session.client.PUT('/api/v1/me/track-preferences', { body: prefs }));
			toast.success(t('tracks.saved'));
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			saving = false;
		}
	}
</script>

<div {@attach init}>
	{#if !prefs}
		<div class="flex justify-center py-6"><Spinner /></div>
	{:else}
		<div class="flex flex-col gap-5">
			<LanguageListField
				label={t('tracks.audio')}
				hint={t('tracks.audioHint')}
				emptyLabel={t('tracks.uiLanguage', { language: uiLanguage })}
				bind:value={prefs.audio_languages}
			/>
			<SelectField
				label={t('tracks.modeLabel')}
				hint={t(`tracks.modeHint.${prefs.subtitle_mode}`)}
				options={modeOptions}
				bind:value={() => prefs?.subtitle_mode ?? 'forced', (v) => prefs && (prefs.subtitle_mode = v as Mode)}
			/>
			{#if prefs.subtitle_mode !== 'off'}
				<LanguageListField
					label={t('tracks.subtitles')}
					emptyLabel={t('tracks.uiLanguage', { language: uiLanguage })}
					bind:value={prefs.subtitle_languages}
				/>
			{/if}
			<p class="text-xs text-muted">{t('tracks.override')}</p>
			<div><Button variant="primary" loading={saving} onclick={save}>{t('common.save')}</Button></div>
		</div>
	{/if}
</div>
