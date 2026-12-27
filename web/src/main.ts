import './from-app/tokens.css';
import './from-app/base.css';
import './app.css';
import { mount } from 'svelte';
import App from './App.svelte';
import { savedLang, setLang } from './from-app/i18n.svelte';
import { savedTheme, setTheme } from './theme';

setTheme(savedTheme());
setLang(savedLang());
mount(App, { target: document.getElementById('app')! });
