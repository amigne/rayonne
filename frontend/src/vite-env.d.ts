/// <reference types="svelte" />
/// <reference types="vite/client" />

interface ImportMetaEnv {
  /** Version of the application, taken from `package.json` by the build. */
  readonly VITE_APP_VERSION: string;
}

interface ImportMeta {
  readonly env: ImportMetaEnv;
}

interface Window {
  /** The captcha of Cloudflare, once its script is loaded. */
  turnstile?: {
    render(element: HTMLElement, options: Record<string, unknown>): string;
    reset(widget: string): void;
    remove(widget: string): void;
  };
}
