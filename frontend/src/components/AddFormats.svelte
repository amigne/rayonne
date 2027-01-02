<script lang="ts">
  import { api, ApiError, type BookRecord } from '../lib/api';
  import type { Dropped } from '../lib/drop';
  import { explain, fill, sending, t } from '../lib/i18n';
  import { notices } from '../lib/notices.svelte';
  import { formatOf, FORMATS } from '../lib/upload.svelte';
  import { holdDuring } from '../lib/unsaved.svelte';
  import Filling from './Filling.svelte';
  import Modal from './Modal.svelte';

  let {
    book,
    busy = $bindable(false),
    onChanged,
  }: {
    book: BookRecord;
    /** Files are being sent, or wait for an answer. */
    busy?: boolean;
    onChanged: () => void;
  } = $props();

  let input = $state<HTMLInputElement>();

  /** The file that leaves, and the part that is sent, once it is known. */
  let leaving = $state.raw<{ name: string; sent?: number } | null>(null);

  interface Question {
    title: string;
    text: string;
    warning: string;
    yes: string;
    answer: (yes: boolean) => void;
  }
  let question = $state.raw<Question | null>(null);

  /** Another book is open, or none: nobody can answer. */
  let gone = false;
  $effect(() => () => {
    gone = true;
    question?.answer(false);
  });

  const sends = $derived(busy && !question ? leaving : null);

  function ask(what: Omit<Question, 'answer'>): Promise<boolean> {
    return new Promise((resolve) => {
      question = {
        ...what,
        answer: (yes) => {
          question = null;
          resolve(yes);
        },
      };
    });
  }

  const askReplace = (format: string, current: string, file: File): Promise<boolean> =>
    ask({
      title: $fill($t('format_replace'), { format }),
      text: $fill($t('format_replace_hint'), {
        current: `${current}.${format.toLowerCase()}`,
        next: file.name,
      }),
      warning: $t('format_replace_warning'),
      yes: $t('format_replace_yes'),
    });

  const askElsewhere = (title: string, file: File): Promise<boolean> =>
    ask({
      title: $t('format_elsewhere'),
      text: $fill($t('format_elsewhere_hint'), { file: file.name, title }),
      warning: '',
      yes: $t('format_elsewhere_yes'),
    });

  /** Why these files cannot be given to the book together, if so. */
  function problem({ files, folders }: Dropped): string {
    if (folders.length) return $t('rejected_folder');
    const formats = files.map(formatOf);
    if (formats.some((format) => !FORMATS.includes(format))) {
      return $t('rejected_unsupported_format');
    }
    return new Set(formats).size < formats.length ? $t('format_twice') : '';
  }

  /** Gives files to the book, after the questions that they raise. */
  export async function add(what: Dropped): Promise<void> {
    const { files } = what;
    if (busy || !(files.length || what.folders.length)) return;
    const wrong = problem(what);
    if (wrong) {
      notices.add({ text: wrong, error: true });
      return;
    }
    busy = true;
    // Someone can open another book in the meantime.
    const to = book;
    try {
      const replaced: File[] = [];
      // All of them first: giving up changes nothing.
      for (const file of files) {
        const current = to.formats.find((f) => f.format.toLowerCase() === formatOf(file));
        if (!current) continue;
        if (!(await askReplace(current.format, current.name, file))) return;
        replaced.push(file);
      }
      for (const file of files) await send(to, file, replaced.includes(file), false);
    } finally {
      busy = false;
      leaving = null;
    }
  }

  async function send(
    to: typeof book,
    file: File,
    replace: boolean,
    elsewhere: boolean,
  ): Promise<void> {
    leaving = { name: file.name };
    try {
      const { status, format } = await holdDuring(
        api.addFormat(to.id, file, { replace, elsewhere }, (sent) => {
          leaving = { name: file.name, sent };
        }),
      );
      const text = $fill($t(`format_${status}`), { format, title: to.title });
      notices.add({ text, error: false });
      if (status !== 'unchanged') onChanged();
    } catch (err) {
      const { code, params } = err instanceof ApiError ? err : {};
      // Someone added it in the meantime, or its real format is another one.
      if (gone) {
        const text = `${to.title} – ${file.name}${$t('colon')} ${$explain(err)}`;
        notices.add({ text, error: true });
      } else if (code === 'format_exists' && !replace) {
        if (await askReplace(`${params?.format}`, `${params?.name}`, file)) {
          await send(to, file, true, elsewhere);
        }
      } else if (code === 'file_elsewhere' && !elsewhere) {
        if (await askElsewhere(`${params?.title}`, file)) await send(to, file, replace, true);
      } else {
        notices.add({ text: `${file.name}${$t('colon')} ${$explain(err)}`, error: true });
      }
    }
  }

  function onInputChange(): void {
    const files = Array.from(input?.files ?? []);
    if (input) input.value = '';
    void add({ files, folders: [] });
  }
</script>

<button class={['link', sends && 'sends']} onclick={() => input?.click()} disabled={busy}>
  {#if sends}<Filling name={sends.name} sent={sends.sent} />{/if}
  {sends ? $sending(sends.sent) : $t('format_add')}
</button>
<input
  bind:this={input}
  type="file"
  multiple
  hidden
  accept={FORMATS.map((format) => `.${format}`).join()}
  aria-label={$t('format_add')}
  onchange={onInputChange}
/>

{#if question}
  <Modal title={question.title} onClose={() => question?.answer(false)}>
    <p>{question.text}</p>
    {#if question.warning}<p class="warning">{question.warning}</p>{/if}
    <div class="buttons">
      <button onclick={() => question?.answer(false)}>{$t('cancel')}</button>
      <button
        class={question.warning ? 'danger' : 'primary'}
        onclick={() => question?.answer(true)}
      >
        {question.yes}
      </button>
    </div>
  </Modal>
{/if}

<style>
  .sends {
    position: relative;
    isolation: isolate;
    overflow: hidden;
  }
  p {
    margin: 0 0 var(--space-3);
    overflow-wrap: anywhere;
  }
  .warning {
    color: var(--muted);
  }
  .buttons {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: var(--space-2);
  }
</style>
