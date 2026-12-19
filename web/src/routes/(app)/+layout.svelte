<script lang="ts">
	import AccessBanner from '#lib/components/AccessBanner.svelte';
	import AppUpdateBanner from '#lib/components/AppUpdateBanner.svelte';
	import ChangeServerButton from '#lib/components/ChangeServerButton.svelte';
	import Logo from '#lib/components/Logo.svelte';
	import NotificationBell from '#lib/components/NotificationBell.svelte';
	import ProfileAvatar from '#lib/components/ProfileAvatar.svelte';
	import NotificationsPanel from '#lib/components/NotificationsPanel.svelte';
	import { notifications } from '#lib/notifications.svelte.ts';
	import UploadsPanel from '#lib/components/UploadsPanel.svelte';
	import { onServerEvents } from '#lib/live.svelte.ts';
	import { session } from '#lib/session.ts';
	import { ADMIN_AREAS } from '#lib/admin-areas.ts';
	import { pluginPages } from '#lib/plugin-pages.svelte.ts';
	import { roleLabel } from '#lib/roles.ts';
	import { PERMISSIONS, SEES_ALL_EVENTS, t } from '@kinovna/core';
	import { toast } from '@kinovna/ui';
	import {
		Clapperboard,
		Download,
		Film,
		House,
		ListVideo,
		LogOut,
		Menu,
		Plug,
		Tv,
		TvMinimal,
		Undo2,
		UserRound,
		UsersRound,
		X
	} from '@lucide/svelte';
	import { goto } from '$app/navigation';
	import { page } from '$app/state';
	import type { Component } from 'svelte';
	import type { LayoutProps } from './$types';

	let { children }: LayoutProps = $props();

	interface Link {
		href: string;
		label: string;
		icon: Component<{ size?: number }>;
	}

	let library = $derived<Link[]>([
		{ href: '/', label: t('nav.home'), icon: House },
		{ href: '/library', label: t('nav.library'), icon: Clapperboard },
		{ href: '/library?kind=movie', label: t('nav.movies'), icon: Film },
		{ href: '/library?kind=series', label: t('nav.series'), icon: Tv },
		{ href: '/lists', label: t('nav.lists'), icon: ListVideo },
		// plugin pages for the main menu (`area = user`)
		...pluginPages.links('user')
	]);
	/** Administration pages the user's role may open, then plugin pages for Administration. */
	let admin = $derived<Link[]>([
		...ADMIN_AREAS.filter((a) => session.canAny(a.permissions)).map((a) => ({
			href: a.href,
			label: t(a.label),
			icon: a.icon
		})),
		...pluginPages.links('admin')
	]);
	/** Plugin pages in their own section (the default `area`). */
	let plugins = $derived<Link[]>(pluginPages.links('extensions'));
	let account = $derived<Link[]>([
		...(session.can(PERMISSIONS.devicesPair) ? [{ href: '/pair', label: t('nav.pair'), icon: TvMinimal }] : []),
		{ href: '/integrations', label: t('nav.myPlugins'), icon: Plug },
		{ href: '/apps', label: t('nav.apps'), icon: Download },
		{ href: '/profile', label: t('nav.profile'), icon: UserRound }
	]);

	/** Loads plugin pages and notifications once after entering the app. */
	function loadPluginPages(_node: HTMLElement) {
		pluginPages.refresh().catch(() => {});
		notifications.load().catch(() => {});
	}

	let menuOpen = $state(false);

	// admin notifications from the server (folder watcher, background jobs)
	onServerEvents(['pending_added', 'job_failed'], (e) => {
		if (!session.canAny(SEES_ALL_EVENTS)) return;
		if (e.kind === 'pending_added') toast.info(e.moved_file_id ? t('pending.live.moved') : t('pending.live.found'));
		if (e.kind === 'job_failed') toast.error(t('pending.live.jobFailed', { kind: String(e.job_kind), error: String(e.error) }));
	});

	function isActive(href: string) {
		const url = new URL(href, page.url.href);
		if (url.pathname === '/') return page.url.pathname === '/';
		// library links differ only by query (`/library?kind=movie`)
		if (url.pathname === '/library') return page.url.pathname === '/library' && url.search === page.url.search;
		return page.url.pathname.startsWith(url.pathname);
	}

	async function signOut() {
		if (session.impersonator) return stopImpersonating();
		await session.logout();
		await goto('/login', { replace: true });
	}

	/** Back to the admin; the app reloads under their account. */
	async function stopImpersonating() {
		await session.stopImpersonating();
		location.assign('/admin/users');
	}
</script>

{#snippet nav(title: string | null, links: Link[])}
	<div class="flex flex-col gap-0.5">
		{#if title}<p class="mt-6 mb-2 px-3 text-xs font-semibold tracking-wider text-faint uppercase">{title}</p>{/if}
		{#each links as link (link.href)}
			<a
				href={link.href}
				onclick={() => (menuOpen = false)}
				aria-current={isActive(link.href) ? 'page' : undefined}
				class={[
					'flex items-center gap-3 rounded-lg px-3 py-2 text-sm font-medium transition-colors',
					isActive(link.href) ? 'bg-accent/12 text-accent' : 'text-muted hover:bg-surface-2 hover:text-text'
				]}
			>
				<link.icon size={18} />
				{link.label}
			</a>
		{/each}
	</div>
{/snippet}

<div class="flex min-h-screen" {@attach loadPluginPages}>
	<aside
		class={[
			'fixed inset-y-0 left-0 z-40 flex w-64 flex-col border-r border-line bg-surface/95 px-3 py-5 backdrop-blur transition-transform lg:translate-x-0',
			menuOpen ? 'translate-x-0' : '-translate-x-full'
		]}
	>
		<div class="mb-6 flex items-center justify-between px-3">
			<a href="/" aria-label={t('nav.home')}><Logo /></a>
			<button class="text-muted lg:hidden" aria-label={t('common.close')} onclick={() => (menuOpen = false)}><X size={20} /></button>
		</div>
		<nav class="flex-1 overflow-y-auto">
			{@render nav(null, library)}
			{#if admin.length > 0}{@render nav(t('nav.admin'), admin)}{/if}
			{#if plugins.length > 0}{@render nav(t('nav.pluginPages'), plugins)}{/if}
			<div class="mt-6">{@render nav(null, account)}</div>
		</nav>
		<!-- name and role on the whole row (next to three icons they were truncated to "m..."), actions below them -->
		<div class="mt-4 border-t border-line px-3 pt-4">
			<a href="/profiles" class="flex items-center gap-3 rounded-lg outline-none focus-visible:ring-2 focus-visible:ring-accent" title={t('profiles.switch')}>
				{#if session.user}
					<ProfileAvatar profile={{ id: session.user.id, name: session.user.display_name, avatar_color: session.user.avatar_color, avatar_url: session.user.avatar_url }} size="sm" />
				{/if}
				<div class="min-w-0 flex-1">
					<p class="truncate text-sm font-medium" title={session.user?.display_name}>{session.user?.display_name}</p>
					<p class="truncate text-xs text-faint">{roleLabel({ key: session.user?.role ?? '', name: session.roleName })}</p>
				</div>
				<UsersRound size={16} class="shrink-0 text-faint" />
			</a>
			<div class="mt-2 flex items-center justify-between">
				<NotificationBell />
				<ChangeServerButton compact />
				<button class="rounded-lg p-2 text-muted hover:bg-surface-2 hover:text-text" aria-label={t('nav.signOut')} onclick={signOut}>
					<LogOut size={18} />
				</button>
			</div>
		</div>
	</aside>

	{#if menuOpen}
		<button class="fixed inset-0 z-30 bg-black/60 lg:hidden" aria-label={t('common.close')} onclick={() => (menuOpen = false)}></button>
	{/if}

	<div class="flex min-w-0 flex-1 flex-col lg:pl-64">
		<div class="sticky top-0 z-20">
		<AppUpdateBanner />
		<AccessBanner />
		{#if session.impersonator}
			<div class="flex flex-wrap items-center justify-center gap-x-4 gap-y-2 bg-accent px-4 py-2 text-sm font-medium text-accent-ink">
				<span>{t('users.impersonating', { name: session.user?.username ?? '' })}</span>
				<button
					class="flex items-center gap-1.5 rounded-lg bg-black/15 px-3 py-1 font-semibold hover:bg-black/25"
					onclick={stopImpersonating}
				>
					<Undo2 size={16} />
					{t('users.stopImpersonating', { name: session.impersonator })}
				</button>
			</div>
		{/if}
		<header class="flex items-center gap-3 border-b border-line bg-bg/80 px-4 py-3 backdrop-blur lg:hidden">
			<button class="rounded-lg p-2 text-muted hover:text-text" aria-label={t('nav.menu')} onclick={() => (menuOpen = true)}>
				<Menu size={20} />
			</button>
			<Logo />
			<div class="ml-auto"><NotificationBell /></div>
		</header>
		</div>
		<main class="mx-auto w-full max-w-[1600px] flex-1 px-4 py-8 md:px-8">
			{@render children()}
		</main>
	</div>
</div>

<UploadsPanel />
<NotificationsPanel />
