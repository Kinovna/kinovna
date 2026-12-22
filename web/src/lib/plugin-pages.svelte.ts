import { session } from '#lib/session.ts';
import { unwrap, type Schemas } from '@kinovna/core';
import {
	Bug,
	Calendar,
	ChartColumn,
	CreditCard,
	Database,
	Download,
	FileText,
	Film,
	Flag,
	Folder,
	FolderOpen,
	HardDrive,
	Landmark,
	Languages,
	List,
	MessageSquarePlus,
	NotebookPen,
	Puzzle,
	Search,
	Settings,
	Shield,
	Sparkles,
	Star,
	Upload,
	Wrench
} from '@lucide/svelte';
import type { Component } from 'svelte';

export type PluginPage = Schemas['PluginPageDto'];
export type PageArea = Schemas['PageAreaDto'];

/** Icons a plugin page can choose (Lucide name); unknown name = puzzle piece. */
const ICONS: Record<string, Component<{ size?: number }>> = {
	bug: Bug,
	calendar: Calendar,
	'chart-column': ChartColumn,
	'credit-card': CreditCard,
	database: Database,
	download: Download,
	'file-text': FileText,
	film: Film,
	flag: Flag,
	folder: Folder,
	'folder-open': FolderOpen,
	'hard-drive': HardDrive,
	landmark: Landmark,
	languages: Languages,
	list: List,
	'message-square-plus': MessageSquarePlus,
	'notebook-pen': NotebookPen,
	puzzle: Puzzle,
	search: Search,
	settings: Settings,
	shield: Shield,
	sparkles: Sparkles,
	star: Star,
	upload: Upload,
	wrench: Wrench
};

export function pageIcon(name: string): Component<{ size?: number }> {
	return ICONS[name] ?? Puzzle;
}

export function pageHref(page: { plugin_id: string; id: string }): string {
	return `/plugins/${page.plugin_id}/${page.id}`;
}

/** Plugin pages the signed-in user's role may open (menu and frame). */
class PluginPages {
	list = $state.raw<PluginPage[]>([]);

	/** Reloads (after sign-in, plugin changes and when the UI address signature expires). */
	async refresh(): Promise<void> {
		this.list = session.user ? await unwrap(session.client.GET('/api/v1/plugin-pages')) : [];
	}

	/** Pages of a menu section (`order`, then name) as menu links. */
	links(area: PageArea) {
		return this.list
			.filter((p) => p.area === area)
			.sort((a, b) => a.order - b.order || a.title.localeCompare(b.title))
			.map((p) => ({ href: pageHref(p), label: p.title, icon: pageIcon(p.icon) }));
	}

	/** File manager opened at a file (`root`, `path` in the storage), `null` = no such plugin. */
	fileManagerHref(rootId: string, relPath: string): string | null {
		const files = this.find('filemanager', 'files');
		if (!files) return null;
		return `${pageHref(files)}?${new URLSearchParams({ root: rootId, path: relPath })}`;
	}

	find(pluginId: string, pageId: string): PluginPage | undefined {
		return this.list.find((p) => p.plugin_id === pluginId && p.id === pageId);
	}
}

export const pluginPages = new PluginPages();
