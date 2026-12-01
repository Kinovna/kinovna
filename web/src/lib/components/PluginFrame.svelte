<script lang="ts">
	import type { PluginPage } from '#lib/plugin-pages.svelte.ts';
	import { session } from '#lib/session.ts';
	import { uploads } from '#lib/uploads.svelte.ts';
	import { ApiError, errorMessage, i18n, unwrap } from '@kinovna/core';
	import { isBridgeMessage, type HostMessage, type PluginContext, type PluginMessage, type UploadFile } from '@kinovna/plugin-ui';
	import { confirm, toast } from '@kinovna/ui';
	import { goto } from '$app/navigation';
	import { untrack } from 'svelte';

	/**
	 * Plugin page: its web UI in an isolated frame (no access to the sign-in and the Kinovna
	 * page) and the bridge through which the UI calls the plugin. Every call goes with the user's sign-in,
	 * the server verifies the permission for the page.
	 */
	/** `query` = page address parameters (`?root=...&path=...`), passed to the plugin UI. */
	let { page, query = '' }: { page: PluginPage; query?: string } = $props();

	let frame = $state<HTMLIFrameElement | null>(null);
	/** Address at open time: a newer signature from a menu refresh does not reload the page. */
	const src = untrack(() => page.url + query);

	/** CSS theme variables the plugin page receives. */
	const THEME_VARS = [
		'--color-bg',
		'--color-surface',
		'--color-surface-2',
		'--color-surface-3',
		'--color-line',
		'--color-text',
		'--color-muted',
		'--color-faint',
		'--color-accent',
		'--color-accent-strong',
		'--color-accent-ink',
		'--color-danger',
		'--color-success',
		'--color-info',
		'--font-sans'
	];

	function context(): PluginContext {
		const style = getComputedStyle(document.documentElement);
		const theme = Object.fromEntries(
			THEME_VARS.map((name) => [name, style.getPropertyValue(name).trim()]).filter(([, value]) => value)
		);
		const user = session.user;
		return {
			plugin: page.plugin_id,
			page: page.id,
			user: {
				id: user?.id ?? '',
				username: user?.username ?? '',
				role: user?.role ?? '',
				roleName: session.roleName,
				permissions: session.permissions
			},
			lang: i18n.locale,
			theme
		};
	}

	function reply(message: HostMessage) {
		// an isolated frame has no origin of its own; we post only to its window
		frame?.contentWindow?.postMessage(message, '*');
	}

	/** Plugin and page valid at open time (uploads call them even after leaving the page). */
	const target = untrack(() => ({ plugin: page.plugin_id, page: page.id }));

	function callPlugin(method: string, params: unknown) {
		return unwrap(
			session.client.POST('/api/v1/plugin-pages/{plugin}/{page}/call', {
				params: { path: target },
				body: { method, params: (params ?? {}) as Record<string, never> }
			})
		);
	}

	/**
	 * File upload: queues the files into Kinovna uploads (they continue after leaving the page). Each one is
	 * opened by a plugin method (verifies permission and target), the result is reported to the page while it is open.
	 */
	function upload(method: string, files: UploadFile[]) {
		uploads.add(
			files.map(({ file, params }) => ({
				file,
				name: typeof params.path === 'string' ? params.path : file.name,
				open: async () => {
					const ticket = (await callPlugin(method, { ...params, size: file.size })) as { id?: unknown };
					if (typeof ticket?.id !== 'string') throw new Error('plugin did not open the upload');
					return ticket.id;
				},
				onfinish: (task) => {
					if (task.state === 'queued' || task.state === 'uploading') return;
					reply({ kinovna: 1, type: 'uploaded', event: { state: task.state, name: file.name, params, error: task.error || undefined } });
				}
			}))
		);
	}

	async function call(id: number, method: string, params: unknown) {
		try {
			const result = await callPlugin(method, params);
			reply({ kinovna: 1, type: 'result', id, ok: true, result });
		} catch (e) {
			const status = e instanceof ApiError ? e.status : 0;
			reply({ kinovna: 1, type: 'result', id, ok: false, error: { status, message: errorMessage(e) } });
		}
	}

	async function onmessage(event: MessageEvent) {
		if (!frame || event.source !== frame.contentWindow || !isBridgeMessage(event.data)) return;
		const msg = event.data as PluginMessage;
		switch (msg.type) {
			case 'ready':
				reply({ kinovna: 1, type: 'init', context: context() });
				break;
			case 'call':
				await call(msg.id, msg.method, msg.params);
				break;
			case 'toast':
				if (msg.tone === 'error') toast.error(msg.message);
				else if (msg.tone === 'success') toast.success(msg.message);
				else toast.info(msg.message);
				break;
			case 'confirm': {
				const value = await confirm({
					title: msg.title,
					message: msg.message,
					confirmLabel: msg.confirm,
					danger: msg.danger
				});
				reply({ kinovna: 1, type: 'confirmed', id: msg.id, value });
				break;
			}
			case 'upload':
				upload(msg.method, msg.files);
				reply({ kinovna: 1, type: 'result', id: msg.id, ok: true, result: null });
				break;
			case 'navigate':
				// only Kinovna pages (no external sites or javascript:)
				if (msg.href.startsWith('/') && !msg.href.startsWith('//')) void goto(msg.href);
				break;
		}
	}
</script>

<svelte:window {onmessage} />

<iframe
	{@attach (el) => {
		frame = el;
		return () => (frame = null);
	}}
	{src}
	title={page.title}
	sandbox="allow-scripts allow-forms allow-popups allow-downloads allow-modals"
	referrerpolicy="no-referrer"
	class="block h-[calc(100dvh-4rem)] w-full rounded-2xl border border-line bg-bg"
></iframe>
