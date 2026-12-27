<script lang="ts">
  // One question, asked once before something that is hard to undo: it names what will happen, and
  // the safe button has the focus.
  import type { Snippet } from 'svelte';
  import { t } from '../from-app/i18n.svelte';
  import { explain, type Failure } from '../lib/failure';
  import { session } from '../lib/session.svelte';
  import Ended from './Ended.svelte';

  let {
    title,
    confirm,
    danger = false,
    ready = true,
    onconfirm,
    onclose,
    children,
    failure = null,
    instead,
  }: {
    title: string;
    confirm: string;
    danger?: boolean;
    /** False until what the question asks for has been given. */
    ready?: boolean;
    /** Does it. The dialog stays open until its owner removes it. */
    onconfirm: () => Promise<void>;
    onclose: () => void;
    children: Snippet;
    failure?: Failure | null;
    /** What can be done about a refusal, when something can. */
    instead?: Snippet;
  } = $props();

  let busy = $state(false);

  async function act(event: SubmitEvent) {
    event.preventDefault();
    busy = true;
    await onconfirm();
    busy = false;
  }

  function modal(dialog: HTMLDialogElement) {
    const opener = document.activeElement as HTMLElement | null;
    dialog.showModal();
    dialog.querySelector<HTMLElement>('[data-safe]')?.focus();
    // Back where the person was, or to the page's heading when that is gone.
    return () => {
      const back = () => (opener?.isConnected ? opener : document.querySelector<HTMLElement>('main h1'))?.focus();
      queueMicrotask(() => {
        back();
        // WebKit may refuse the focus until the next frame, to a new page's heading too. That frame
        // may be late: somebody who writes elsewhere by then keeps the focus.
        requestAnimationFrame(() => {
          if (document.activeElement === document.body) back();
        });
      });
    };
  }
</script>

<dialog {@attach modal} aria-labelledby="dialog-title" oncancel={(e) => (e.preventDefault(), busy || onclose())}>
  <form onsubmit={act}>
    <h2 id="dialog-title">{title}</h2>
    <div class="body">{@render children()}</div>
    {#if session.ended}
      <Ended />
    {:else if failure}
      <div class="note warn" role="alert">
        <p>{explain(failure)}</p>
        {@render instead?.()}
      </div>
    {/if}
    <footer>
      <button type="button" class="btn" data-safe disabled={busy} onclick={onclose}>{t('Annuler')}</button>
      <button type="submit" class="btn {danger ? 'danger solid' : 'primary'}" disabled={busy || !ready}>{confirm}</button>
    </footer>
  </form>
</dialog>

<style>
  dialog {
    width: min(480px, calc(100vw - 32px));
    padding: 0;
    border: 1px solid var(--line-strong);
    border-radius: 16px;
    background: var(--surface);
    color: var(--text);
    box-shadow: var(--shadow);
  }
  dialog::backdrop {
    background: rgba(10, 20, 16, 0.45);
  }
  form {
    padding: 22px 24px 20px;
  }
  h2 {
    overflow-wrap: anywhere;
  }
  .body {
    margin-top: 10px;
    display: grid;
    gap: 10px;
    font-size: var(--fs-body);
    color: var(--text-2);
    overflow-wrap: anywhere;
  }
  footer {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: 8px;
    margin-top: 20px;
  }
</style>
