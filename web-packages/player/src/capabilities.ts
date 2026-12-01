// Capability profile of a browser client (server spec 5.9).

import { unwrap, type Session } from '@kinovna/core';
import type { CapabilityProfile } from './types';

const hdrVideo = (codec: string, hdr: string[]) => ({
	codec,
	max_width: 3840,
	max_height: 2160,
	max_bit_depth: 10,
	hdr,
	dv_profiles: []
});

/**
 * movi-player demuxes MKV/MP4 itself and decodes through WebCodecs with an FFmpeg-WASM fallback,
 * so with WebCodecs the browser plays nearly anything directly. Without it only HLS is left.
 */
export function webProfile(): CapabilityProfile {
	const webCodecs = typeof globalThis.VideoDecoder === 'function' && typeof globalThis.AudioDecoder === 'function';
	if (!webCodecs) {
		return {
			player: 'html5',
			delivery: { direct: false, hls: true },
			containers: [],
			video: [{ codec: 'h264', max_width: 1920, max_height: 1080, max_bit_depth: 8, hdr: [], dv_profiles: [] }],
			audio: [{ codec: 'aac', max_channels: 2 }],
			audio_passthrough: [],
			subtitles: { render_text: ['webvtt'], render_image: [], embedded: false },
			max_bitrate: null
		};
	}
	const audio = (codec: string, max_channels = 8) => ({ codec, max_channels });
	return {
		player: 'movi',
		delivery: { direct: true, hls: true },
		containers: ['mkv', 'mp4', 'm4v', 'mov', 'webm', 'ts', 'm2ts'],
		video: [
			hdrVideo('hevc', ['hdr10', 'hdr10plus', 'hlg']),
			// 8-bit H.264 tagged HDR10/HLG (rare encodes): decodes like any H.264, the browser
			// maps the PQ/HLG colours to the screen; better than refusing to play
			{ ...hdrVideo('h264', ['hdr10', 'hlg']), max_bit_depth: 8 },
			hdrVideo('av1', ['hdr10', 'hlg']),
			hdrVideo('vp9', ['hdr10', 'hlg'])
		],
		audio: [
			audio('aac'),
			audio('mp3', 2),
			audio('opus'),
			audio('vorbis'),
			audio('flac'),
			audio('ac3', 6),
			audio('eac3'),
			audio('dts'),
			audio('truehd'),
			audio('pcm')
		],
		audio_passthrough: [],
		// embedded tracks are drawn by movi-player; external ones arrive as WebVTT (SubtitleRenderer)
		subtitles: { render_text: ['webvtt'], render_image: ['pgs'], embedded: true },
		max_bitrate: null
	};
}

/**
 * Desktop app: mpv (FFmpeg) plays practically everything, so every container and codec goes
 * direct. Profiles are explicit lists, therefore this one is deliberately broad; HLS stays as
 * the fallback for sources without Range support.
 */
export function desktopProfile(): CapabilityProfile {
	// mpv tone-maps HDR of any codec (also 10-bit H.264 HDR10), so every codec lists all HDR formats
	const HDR = ['hdr10', 'hdr10plus', 'hlg'];
	const video = (codec: string, dv_profiles: number[] = []) => ({
		codec,
		max_width: 7680,
		max_height: 4320,
		max_bit_depth: 12,
		hdr: HDR,
		dv_profiles
	});
	const audio = (codec: string) => ({ codec, max_channels: 8 });
	return {
		player: 'mpv',
		delivery: { direct: true, hls: true },
		containers: ['mkv', 'mp4', 'm4v', 'mov', 'webm', 'ts', 'm2ts', 'avi', 'mpg', 'wmv', 'flv', 'ogg', 'mxf'],
		video: [
			video('hevc', [4, 5, 7, 8]),
			video('h264'),
			video('av1', [10]),
			video('vp9'),
			...['vp8', 'mpeg2video', 'mpeg4', 'mpeg1video', 'vc1', 'wmv3', 'msmpeg4v3', 'h263', 'mjpeg', 'prores', 'theora', 'dnxhd'].map((codec) =>
				video(codec)
			)
		],
		audio: [
			'aac', 'mp3', 'mp2', 'opus', 'vorbis', 'flac', 'alac', 'ac3', 'eac3', 'dts', 'truehd', 'mlp', 'pcm', 'wmav2', 'wmapro', 'wmalossless', 'amr_nb', 'amr_wb'
		].map(audio),
		audio_passthrough: [],
		// embedded tracks are read from the file, external ones arrive as ASS or WebVTT
		subtitles: { render_text: ['webvtt', 'srt', 'ass'], render_image: ['pgs', 'dvb', 'vobsub'], embedded: true },
		max_bitrate: null
	};
}

const STORAGE_PREFIX = 'kinovna.capabilities.';

/**
 * Sends the profile to the server when it changed since the last time, so a profile the admin
 * edited by hand is not overwritten on every start.
 */
export async function syncCapabilities(session: Session, profile: CapabilityProfile): Promise<void> {
	const deviceId = session.deviceId;
	if (!deviceId) return;
	const key = STORAGE_PREFIX + deviceId;
	const json = JSON.stringify(profile);
	if (localStorage.getItem(key) === json) return;
	await unwrap(
		session.client.PUT('/api/v1/devices/{id}/capabilities', { params: { path: { id: deviceId } }, body: profile })
	);
	localStorage.setItem(key, json);
}
