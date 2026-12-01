import { LANGUAGE_CODES, languageName } from '@kinovna/core';

export { LANGUAGE_CODES, languageName };

export function languageOptions() {
	return LANGUAGE_CODES.map((code) => ({ value: code, label: languageName(code) }));
}
