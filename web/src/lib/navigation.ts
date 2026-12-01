// Navigation helpers.

/** Path inside Kinovna to continue to (`?next=`), otherwise home. */
export function safeNext(next: string | null | undefined): string {
	return next && next.startsWith('/') && !next.startsWith('//') ? next : '/';
}
