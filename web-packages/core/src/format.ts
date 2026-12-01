// Locale-aware formatting helpers.

import { i18n, t } from './i18n.svelte';
import type { Schemas } from '@kinovna/api-client';
import { appVersion, devicePlatform, isDesktop } from './platform';

const UNITS = ['B', 'KB', 'MB', 'GB', 'TB', 'PB'];

export function formatBytes(bytes: number | null | undefined): string {
	if (bytes == null) return '–';
	let value = bytes;
	let unit = 0;
	while (value >= 1024 && unit < UNITS.length - 1) {
		value /= 1024;
		unit++;
	}
	const digits = unit === 0 || value >= 100 ? 0 : 1;
	return `${value.toLocaleString(i18n.locale, { maximumFractionDigits: digits })} ${UNITS[unit]}`;
}

/** "2 h 35 min", "45 min", "12 s" */
export function formatDuration(ms: number | null | undefined): string {
	if (ms == null) return '–';
	const totalMinutes = Math.round(ms / 60000);
	if (totalMinutes < 1) return t('format.seconds', { count: Math.round(ms / 1000) });
	const hours = Math.floor(totalMinutes / 60);
	const minutes = totalMinutes % 60;
	if (hours === 0) return t('format.minutes', { count: minutes });
	return t('format.hoursMinutes', { hours, minutes });
}

/** Player clock: "1:02:05", "4:09". */
export function formatClock(ms: number | null | undefined): string {
	const total = Math.max(0, Math.floor((ms ?? 0) / 1000));
	const h = Math.floor(total / 3600);
	const m = Math.floor((total % 3600) / 60);
	const s = String(total % 60).padStart(2, '0');
	return h > 0 ? `${h}:${String(m).padStart(2, '0')}:${s}` : `${m}:${s}`;
}

export function formatRuntime(minutes: number | null | undefined): string {
	return minutes == null ? '–' : formatDuration(minutes * 60000);
}

export function formatDateTime(iso: string | null | undefined): string {
	if (!iso) return '–';
	return new Date(iso).toLocaleString(i18n.locale, { dateStyle: 'medium', timeStyle: 'short' });
}

export function formatDate(iso: string | null | undefined): string {
	if (!iso) return '–';
	return new Date(iso).toLocaleDateString(i18n.locale, { dateStyle: 'medium' });
}

/** Readable device name, e.g. "Firefox on Windows". */
export function deviceName(): string {
	const ua = globalThis.navigator?.userAgent ?? '';
	const browser = isDesktop() ? 'Kinovna Desktop' : /Edg\//.test(ua) ? 'Edge' : /Firefox\//.test(ua) ? 'Firefox' : /Chrome\//.test(ua) ? 'Chrome' : /Safari\//.test(ua) ? 'Safari' : 'Browser';
	const os = /Windows/.test(ua) ? 'Windows' : /Mac OS/.test(ua) ? 'macOS' : /Android/.test(ua) ? 'Android' : /Linux/.test(ua) ? 'Linux' : /iPhone|iPad/.test(ua) ? 'iOS' : '';
	return os ? t('format.deviceName', { browser, os }) : browser;
}

/** Device registered on sign-in, setup and pairing. */
export function deviceInfo(): Schemas['DeviceInfo'] {
	return { name: deviceName(), platform: devicePlatform(), app_version: appVersion() };
}

/** TMDB rating (0–10) with one decimal in the interface language, e.g. "7,8". */
export function formatRating(value: number): string {
	return new Intl.NumberFormat(i18n.locale, { minimumFractionDigits: 1, maximumFractionDigits: 1 }).format(value);
}
