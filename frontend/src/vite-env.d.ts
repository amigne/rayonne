/// <reference types="svelte" />
/// <reference types="vite/client" />

interface ImportMetaEnv {
  /** Version of the application, taken from `package.json` by the build. */
  readonly VITE_APP_VERSION: string;
}

interface ImportMeta {
  readonly env: ImportMetaEnv;
}

// epub.js n'expose pas de types ; on l'utilise en `any`.
declare module 'epubjs';
