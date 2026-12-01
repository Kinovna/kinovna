import { Session } from '@kinovna/core';

/**
 * The signed-in session. A module singleton is safe here: the app is a client-only SPA
 * (`ssr = false`), so state never leaks between users. Used by components and `load` functions.
 */
export const session = new Session('');
