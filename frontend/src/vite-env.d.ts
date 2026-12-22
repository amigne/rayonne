/// <reference types="svelte" />
/// <reference types="vite/client" />

interface ImportMetaEnv {
  /** Version de l'application, injectée au build depuis `package.json`. */
  readonly VITE_APP_VERSION: string;
}

interface ImportMeta {
  readonly env: ImportMetaEnv;
}

// epub.js n'expose pas de types ; on l'utilise en `any`.
declare module 'epubjs';
