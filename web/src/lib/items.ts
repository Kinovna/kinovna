export { cardText, episodeCode } from '@kinovna/core';

/**
 * The season picked on a series page (series id → season id). A reload of the page (marking watched,
 * live events) keeps it instead of jumping to where the user left off.
 */
export const chosenSeasons = new Map<string, string>();

/** Responsive grid of poster cards (library, lists, home grids). */
export const POSTER_GRID = 'grid grid-cols-2 gap-x-4 gap-y-6 sm:grid-cols-3 md:grid-cols-4 lg:grid-cols-5 xl:grid-cols-6 2xl:grid-cols-8';
