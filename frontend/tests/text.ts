import { createRawSnippet } from 'svelte';

/** Content for a component that shows some. */
export const html = (markup: string) => createRawSnippet(() => ({ render: () => markup }));
