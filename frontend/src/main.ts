import './app.css';
import { mount } from 'svelte';
import App from './App.svelte';
import { locale } from './lib/i18n';

// For the browser and for screen readers.
locale.subscribe((language) => {
  document.documentElement.lang = language;
});

const app = mount(App, {
  target: document.getElementById('app')!,
});

export default app;
