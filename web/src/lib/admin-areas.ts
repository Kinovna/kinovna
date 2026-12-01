import { PERMISSIONS as P } from '@kinovna/core';
import {
	CalendarClock,
	HardDrive,
	LayoutDashboard,
	MonitorSmartphone,
	Plus,
	Puzzle,
	ScanSearch,
	Server,
	Settings,
	ShieldCheck,
	ShieldEllipsis,
	Users
} from '@lucide/svelte';
import type { Component } from 'svelte';

/** An administration page and the permissions that open it (any of them). */
export interface AdminArea {
	href: string;
	/** Locale key of the navigation label. */
	label: string;
	icon: Component<{ size?: number }>;
	permissions: readonly string[];
}

export const ADMIN_AREAS: readonly AdminArea[] = [
	{ href: '/admin/overview', label: 'nav.overview', icon: LayoutDashboard, permissions: [P.systemOverview, P.systemInfo] },
	{ href: '/admin/add', label: 'nav.add', icon: Plus, permissions: [P.libraryAdd] },
	{ href: '/admin/storage', label: 'nav.storage', icon: HardDrive, permissions: [P.storageManage] },
	{ href: '/admin/pending', label: 'nav.pending', icon: ScanSearch, permissions: [P.libraryPending] },
	{ href: '/admin/tasks', label: 'nav.tasks', icon: CalendarClock, permissions: [P.tasksRun, P.tasksSchedule] },
	{ href: '/admin/plugins', label: 'nav.plugins', icon: Puzzle, permissions: [P.pluginsInstall, P.pluginsConfigure] },
	{ href: '/admin/transforms', label: 'nav.transforms', icon: ShieldEllipsis, permissions: [P.storageManage] },
	{ href: '/admin/settings', label: 'nav.settings', icon: Settings, permissions: [P.settingsManage] },
	{ href: '/admin/users', label: 'nav.users', icon: Users, permissions: [P.usersManage] },
	{ href: '/admin/roles', label: 'nav.roles', icon: ShieldCheck, permissions: [P.rolesManage] },
	{ href: '/admin/devices', label: 'nav.devices', icon: MonitorSmartphone, permissions: [P.devicesManage] },
	{ href: '/admin/system', label: 'nav.system', icon: Server, permissions: [P.systemInfo, P.systemLogs] }
];

/** Administration area of a path (`/admin/users/…` → users), `undefined` outside administration. */
export function adminArea(path: string): AdminArea | undefined {
	return ADMIN_AREAS.find((a) => path === a.href || path.startsWith(`${a.href}/`));
}
