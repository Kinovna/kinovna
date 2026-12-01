<script lang="ts">
	import type { PlayerAdapter } from '@kinovna/player';
	import { t } from '@kinovna/core';
	import { Volume1, Volume2, VolumeX } from '@lucide/svelte';

	/** Mute button with a volume slider that opens on hover (players with extras only). */
	let { adapter }: { adapter: PlayerAdapter } = $props();

	let volume = $state({ level: 100, muted: false });
	let extras = $derived(adapter.extras());
	let silent = $derived(volume.muted || volume.level === 0);

	function subscribe(_node: HTMLElement) {
		const sync = () => (volume = adapter.extras()?.volume() ?? volume);
		sync();
		return adapter.on('extras', sync);
	}

	function set(level: number, muted: boolean) {
		volume = { level, muted };
		extras?.setVolume(level, muted);
	}
</script>

{#if extras}
	<div class="group flex items-center" {@attach subscribe}>
		<button
			class="rounded-full p-2 hover:bg-white/10"
			onclick={() => set(volume.level || 100, !silent)}
			aria-label={silent ? t('player.unmute') : t('player.mute')}
			title={silent ? t('player.unmute') : t('player.mute')}
		>
			{#if silent}<VolumeX size={20} />{:else if volume.level < 50}<Volume1 size={20} />{:else}<Volume2 size={20} />{/if}
		</button>
		<input
			type="range"
			min="0"
			max="130"
			step="1"
			value={volume.muted ? 0 : volume.level}
			aria-label={t('player.volume')}
			class="w-0 opacity-0 transition-all duration-200 group-focus-within:w-24 group-focus-within:opacity-100 group-hover:w-24 group-hover:opacity-100 accent-[var(--color-accent)]"
			oninput={(e) => set(Number(e.currentTarget.value), false)}
		/>
	</div>
{/if}
