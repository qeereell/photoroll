import {useEffect, useRef, useState} from 'react';
import {getVersion} from '@tauri-apps/api/app';
import {invoke} from '@tauri-apps/api/core';
import {ExternalLink, RefreshCw} from 'lucide-react';
import './update-settings.css';

type Comparison = 'update_available' | 'up_to_date' | 'installed_newer';
type UpdateResult = {status: 'no_releases'} | {
  status: 'release';
  comparison: Comparison;
  tag: string;
  publication_date: string;
  notes: string;
};
type State = {status: 'idle' | 'checking'} | {status: 'error'; message: string} | UpdateResult;

const dates = new Intl.DateTimeFormat('ru-RU', {dateStyle: 'long', timeZone: 'UTC'});
const messages: Record<Exclude<Comparison, 'update_available'>, string> = {
  up_to_date: 'У вас установлена последняя версия.',
  installed_newer: 'Установленная версия новее опубликованной.',
};

function errorMessage(error: unknown) {
  if (error === 'network') return 'Не удалось связаться с GitHub. Проверьте подключение и повторите попытку.';
  if (error === 'rate_limited') return 'Достигнут лимит запросов GitHub. Повторите попытку позже.';
  return 'GitHub вернул некорректный ответ. Повторите попытку позже.';
}

export default function UpdateSettings({active}: {active: boolean}) {
  const [version, setVersion] = useState<string>();
  const [state, setState] = useState<State>({status: 'idle'});
  const [openFailed, setOpenFailed] = useState(false);
  const checking = useRef(false);

  useEffect(() => {
    let mounted = true;
    void getVersion().then(value => {
      if (mounted) setVersion(`v${value}`);
    }).catch(() => {
      if (mounted) setVersion('Недоступна');
    });
    return () => {mounted = false;};
  }, []);

  async function check() {
    if (checking.current) return;
    checking.current = true;
    setOpenFailed(false);
    setState({status: 'checking'});
    try {
      setState(await invoke<UpdateResult>('check_update'));
    } catch (error) {
      setState({status: 'error', message: errorMessage(error)});
    } finally {
      checking.current = false;
    }
  }

  async function openRelease(tag: string) {
    setOpenFailed(false);
    try {
      await invoke('open_release_page', {tag});
    } catch {
      setOpenFailed(true);
    }
  }

  const busy = state.status === 'checking';
  const statusText = state.status === 'release'
    ? state.comparison === 'update_available' ? `Доступно обновление ${state.tag}.` : messages[state.comparison]
    : state.status === 'no_releases' ? 'Опубликованных стабильных выпусков пока нет.'
    : state.status === 'error' ? state.message
    : busy ? 'Проверяем обновления…' : '';

  return (
    <section hidden={!active} className="settings-content update-settings" role="tabpanel"
      id="settings-updates-panel" aria-labelledby="settings-updates-tab">
      <div className="update-summary">
        <dl><dt>Установленная версия</dt><dd>{version ?? '…'}</dd></dl>
        <button type="button" className="primary" aria-disabled={busy} onClick={() => void check()}>
          <RefreshCw size={17} aria-hidden="true" />Проверить обновления
        </button>
      </div>
      <div className="update-status" role="status">{statusText}</div>
      {state.status === 'release' && (
        <section className="update-release" aria-label="Последний выпуск">
          <h3>Выпуск {state.tag}</h3>
          <time dateTime={state.publication_date}>
            {dates.format(new Date(`${state.publication_date}T00:00:00Z`))}
          </time>
          <h4 id="update-notes-label">Что изменилось</h4>
          {state.notes.trim() ? (
            <div className="update-notes" role="region" aria-labelledby="update-notes-label" tabIndex={0}>
              {state.notes}
            </div>
          ) : <p>Описание выпуска отсутствует.</p>}
          <button type="button" onClick={() => void openRelease(state.tag)}>
            <ExternalLink size={17} aria-hidden="true" />Открыть выпуск на GitHub
          </button>
          {openFailed && <p role="alert">Не удалось открыть страницу выпуска в браузере.</p>}
        </section>
      )}
    </section>
  );
}
