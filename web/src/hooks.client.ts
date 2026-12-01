/** Unexpected errors (render, load) keep their cause in the console and show their message on the error page. */
export function handleError({ error, event, status, message }: { error: unknown; event: { url: URL }; status: number; message: string }) {
	console.error(`[kinovna] ${status} ${event.url.pathname}`, error);
	return { message: error instanceof Error ? error.message : message };
}
