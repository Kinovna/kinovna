<script lang="ts">
	import { profileColor } from '@kinovna/core';
	import { Lock } from '@lucide/svelte';

	/** Round avatar of a profile: initial on the profile colour, a lock for a restricted profile. */
	let {
		profile,
		size = 'md'
	}: {
		profile: { id: string; name: string; avatar_color?: string | null; restricted?: boolean };
		size?: 'sm' | 'md' | 'xl';
	} = $props();
</script>

<span
	class={[
		'relative flex shrink-0 items-center justify-center rounded-full font-bold text-white uppercase shadow-inner',
		{ 'size-8 text-sm': size === 'sm', 'size-12 text-lg': size === 'md', 'size-28 text-5xl': size === 'xl' }
	]}
	style:background-color={profileColor(profile)}
>
	{profile.name.slice(0, 1)}
	{#if profile.restricted}
		<span
			class={[
				'absolute -right-1 -bottom-1 flex items-center justify-center rounded-full border-2 border-bg bg-surface text-accent',
				size === 'xl' ? 'p-1.5' : 'p-0.5'
			]}
		>
			<Lock size={size === 'xl' ? 18 : 10} />
		</span>
	{/if}
</span>
