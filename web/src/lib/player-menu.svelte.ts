/** The one player menu that is open (opening another closes it); the bar stays visible meanwhile. */
export const playerMenu = $state<{ open: symbol | null }>({ open: null });
