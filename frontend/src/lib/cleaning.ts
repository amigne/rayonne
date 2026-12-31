import { derived } from 'svelte/store';
import type { CleanedFile, CleaningDecision } from './api';
import { fileSize, fill, shownTitle, t } from './i18n';

/** What was decided for a file of the archive, without its name. */
export const decisionText = derived(
  [t, fill, fileSize],
  ([$t, $fill, $fileSize]) =>
    ({ code, to, before, after }: CleaningDecision): string => {
      const text = $fill($t(`clean_${code}`), { to: to ?? '' });
      if (before === undefined) return text;
      return after
        ? `${text} (${$fileSize(before)} → ${$fileSize(after)})`
        : `${text} (${$fileSize(before)})`;
    },
);

/** What became of a file as a whole. */
export const resultText = derived(
  t,
  ($t) =>
    ({ result, detail }: CleanedFile, simulation = false): string => {
      const would = simulation && result === 'cleaned';
      const text = $t(would ? 'clean_simulated' : `clean_result_${result}`);
      if (!detail) return text;
      const where = detail.file ? ` (${detail.file})` : '';
      return `${text} ${$t(`clean_difference_${detail.difference}`)}${where}`;
    },
);

/** The log of a file as text, to save it. */
export const logText = derived(
  [t, fill, shownTitle, decisionText, resultText],
  ([$t, $fill, $shownTitle, $decisionText, $resultText]) =>
    (file: CleanedFile, simulation = false): string =>
      [
        `${$shownTitle(file)} - ${file.format} - ${file.at}`,
        `  ${$resultText(file, simulation)}`,
        ...file.decisions.map((d) => `  - ${d.file}: ${$decisionText(d)}`),
        ...(file.left_out ? [`  ${$fill($t('cleaning_left_out'), { count: file.left_out })}`] : []),
      ].join('\n'),
);

/**
 * Adds files to the log on screen, from the last one that was looked at. A file has one
 * place in it.
 */
export function merged(shown: CleanedFile[], others: CleanedFile[]): CleanedFile[] {
  const files = new Map<string, CleanedFile>();
  for (const file of [...shown, ...others]) {
    const key = `${file.book_id} ${file.format}`;
    const known = files.get(key);
    if (!known || known.number <= file.number) files.set(key, file);
  }
  return [...files.values()].sort((a, b) => b.number - a.number);
}
