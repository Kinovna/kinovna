import { session } from '#lib/session.ts';
import { Notifications } from '@kinovna/core';
import { toast } from '@kinovna/ui';

/** Signed-in user's notifications; new ones are also announced with a toast. */
export const notifications = new Notifications(session, (n) => toast.info(n.title));

/** Open notifications panel (the bell is in the menu and the mobile header, but there is only one panel). */
export const notificationsPanel = $state({ open: false });
