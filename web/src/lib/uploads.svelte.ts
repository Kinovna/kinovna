// File upload to storage (plugin pages, e.g. Files). Runs in Kinovna, not in the plugin page:
// continues after navigating elsewhere in the app, progress is shown by UploadsPanel.
//
// Each file: first has the upload opened (`open`, a plugin method -> `{ id }`), then
// sends chunks to the server (`PUT /uploads/{id}?offset=`). Chunks because of proxy limits (Cloudflare
// 100 MB, nginx 1 MB by default) and to resume after an outage: the server says how much it already has,
// and it continues from there. When a proxy rejects a chunk as too large (413), it shrinks.

import { session } from '#lib/session.ts';
import { ApiError, errorMessage, unwrap } from '@kinovna/core';

/** Default chunk size (below the Cloudflare limit, progress moves even on a slow link). */
const CHUNK_BYTES = 8 * 1024 * 1024;
/** Smallest chunk (below the nginx default limit of 1 MB). */
const MIN_CHUNK_BYTES = 512 * 1024;
/** Chunk size the proxy lets through (learned from a 413 response, applies to following files). */
let chunkBytes = CHUNK_BYTES;
/** How many files upload at the same time. */
const PARALLEL = 2;
/** Chunk retries after a network outage. */
const RETRIES = 4;

export type UploadState = 'queued' | 'uploading' | 'done' | 'failed' | 'cancelled';

export interface UploadRequest {
	file: File;
	/** Displayed name (with the subfolder for folder uploads). */
	name: string;
	/** Opens the upload on the server (plugin method), returns its ID. */
	open: () => Promise<string>;
	/** After finishing (done, error, cancelled). */
	onfinish?: (task: UploadTask) => void;
}

export class UploadTask {
	readonly key = crypto.randomUUID();
	readonly name: string;
	readonly size: number;
	sent = $state(0);
	state = $state<UploadState>('queued');
	error = $state('');
	/** Server upload ID (after opening). */
	uploadId: string | null = null;
	abort: AbortController | null = null;

	constructor(readonly request: UploadRequest) {
		this.name = request.name;
		this.size = request.file.size;
	}

	get finished() {
		return this.state === 'done' || this.state === 'failed' || this.state === 'cancelled';
	}
}

const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));

async function status(id: string) {
	return unwrap(session.client.GET('/api/v1/uploads/{id}', { params: { path: { id } } }));
}

async function putChunk(id: string, offset: number, chunk: Blob, signal: AbortSignal) {
	return unwrap(
		session.client.PUT('/api/v1/uploads/{id}', {
			params: { path: { id }, query: { offset } },
			body: chunk as unknown as number[],
			bodySerializer: (body) => body as unknown as Blob,
			headers: { 'content-type': 'application/octet-stream' },
			signal
		})
	);
}

class Uploads {
	tasks = $state<UploadTask[]>([]);

	active = $derived(this.tasks.filter((t) => !t.finished));
	done = $derived(this.tasks.filter((t) => t.state === 'done').length);

	add(requests: UploadRequest[]) {
		this.tasks.push(...requests.map((r) => new UploadTask(r)));
		this.pump();
	}

	/** Starts waiting ones while there is room. */
	private pump() {
		let running = this.tasks.filter((t) => t.state === 'uploading').length;
		for (const task of this.tasks) {
			if (running >= PARALLEL) break;
			if (task.state !== 'queued') continue;
			running++;
			task.state = 'uploading';
			void this.run(task).finally(() => {
				task.abort = null;
				task.request.onfinish?.(task);
				this.pump();
			});
		}
	}

	private async run(task: UploadTask) {
		task.abort = new AbortController();
		const signal = task.abort.signal;
		try {
			// a retry resumes if the server still knows the upload
			const known = task.uploadId ? await status(task.uploadId).catch(() => null) : null;
			let id = task.uploadId;
			if (known && id) task.sent = known.received;
			else {
				task.sent = 0;
				id = task.uploadId = await task.request.open();
			}
			const file = task.request.file;
			let failures = 0;
			// an empty file is completed by one empty chunk
			while (task.sent < task.size || task.size === 0) {
				if (signal.aborted) return;
				const end = Math.min(task.sent + chunkBytes, task.size);
				try {
					const result = await putChunk(id, task.sent, file.slice(task.sent, end), signal);
					task.sent = result.received;
					failures = 0;
					if (result.done) break;
				} catch (e) {
					if (signal.aborted) return;
					// the proxy (nginx) rejected the request size: smaller chunks, nothing was sent
					if (e instanceof ApiError && e.status === 413 && chunkBytes > MIN_CHUNK_BYTES) {
						chunkBytes = Math.max(MIN_CHUNK_BYTES, chunkBytes / 4);
						continue;
					}
					// offset mismatch (chunk arrived, response did not) or outage: ask where the server is
					const retryable = !(e instanceof ApiError) || e.status === 409 || e.status >= 500;
					if (!retryable || ++failures > RETRIES) throw e;
					await wait(1000 * failures);
					// the server no longer knows the upload (target appeared meanwhile, cancelled): the original error applies
					const known = await status(id).catch(() => null);
					if (!known) throw e;
					task.sent = known.received;
				}
			}
			task.state = 'done';
		} catch (e) {
			if (signal.aborted) return;
			task.state = 'failed';
			task.error = errorMessage(e);
		}
	}

	cancel(task: UploadTask) {
		if (task.finished) return;
		const wasRunning = task.state === 'uploading';
		task.state = 'cancelled';
		task.abort?.abort();
		if (task.uploadId) {
			void session.client.DELETE('/api/v1/uploads/{id}', { params: { path: { id: task.uploadId } } }).catch(() => {});
		}
		// a waiting one never started, nobody else reports it
		if (!wasRunning) task.request.onfinish?.(task);
	}

	cancelAll() {
		for (const task of [...this.active]) this.cancel(task);
	}

	/** Retry: resumes where the server stopped, otherwise from the beginning. */
	retry(task: UploadTask) {
		if (task.state !== 'failed') return;
		task.state = 'queued';
		task.error = '';
		this.pump();
	}

	/** Hides finished and cancelled ones (running ones stay). */
	clear() {
		this.tasks = this.tasks.filter((t) => !t.finished);
	}
}

export const uploads = new Uploads();
