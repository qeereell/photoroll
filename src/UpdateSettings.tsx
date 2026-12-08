import {useEffect, useRef, useState} from 'react';
import {getVersion} from '@tauri-apps/api/app';
import {Channel, invoke} from '@tauri-apps/api/core';
import {Download, ExternalLink, RefreshCw} from 'lucide-react';
import './update-settings.css';

type Comparison = 'update_available' | 'up_to_date' | 'installed_newer';
type UpdateResult = {status: 'no_releases'} | {
  status: 'release';
  comparison: Comparison;
  tag: string;
  publication_date: string;
  notes: string;
  installable: boolean;
};
type State = {status: 'idle' | 'checking'} | {status: 'error'; message: string} | UpdateResult;
type Progress =
  | {stage: 'checking' | 'verifying' | 'preparing' | 'restarting'}
  | {stage: 'downloading'; received: number; total: number};

const dates = new Intl.DateTimeFormat('ru-RU', {dateStyle: 'long', timeZone: 'UTC'});
const sizes = new Intl.NumberFormat('ru-RU', {maximumFractionDigits: 1});
const mib = (bytes: number) => sizes.format(bytes / 1048576);
const installStages: Record<Progress['stage'], string> = {
  checking: 'Проверяем выпуск…',
  downloading: 'Скачиваем обновление…',
  verifying: 'Проверяем целостность архива…',
  preparing: 'Подготавливаем замену файлов…',
  restarting: 'Перезапускаем Photo Roll…',
};
const outcomes: Record<string, string> = {
  installed: 'Обновление установлено.',
  rolled_back: 'Обновление не удалось. Предыдущая версия восстановлена.',
  shutdown_failed: 'Photo Roll не успел завершить работу. Повторите установку после завершения фоновых задач.',
  recovery_required: 'Для восстановления Photo Roll закройте программы, использующие файлы приложения, и запустите его снова.',
};
const messages: Record<Exclude<Comparison, 'update_available'>, string> = {
  up_to_date: 'У вас установлена последняя версия.',
  installed_newer: 'Установленная версия новее опубликованной.',
};

function errorMessage(error: unknown) {
  if (error === 'network') return 'Не удалось связаться с GitHub. Проверьте подключение и повторите попытку.';
  if (error === 'rate_limited') return 'Достигнут лимит запросов GitHub. Повторите попытку позже.';
  return 'GitHub вернул некорректный ответ. Повторите попытку позже.';
}

function installError(error: unknown) {
  switch (error) {
    case 'network':
    case 'rate_limited':
    case 'invalid_response': return errorMessage(error);
    case 'asset_unavailable': return 'Выпуск изменился или архив недоступен. Проверьте обновления ещё раз.';
    case 'invalid_package': return 'Архив повреждён или не соответствует выпуску. Установка остановлена.';
    case 'busy': return 'Обновление уже выполняется.';
    default: return 'Не удалось подготовить установку. Проверьте свободное место и доступ к папке Photo Roll.';
  }
}

export function useUpdates() {
  const [version, setVersion] = useState<string>();
  const [state, setState] = useState<State>({status: 'idle'});
  const [openFailed, setOpenFailed] = useState(false);
  const checking = useRef(false);
  const installing = useRef(false);
  const [progress, setProgress] = useState<Progress>();
  const [installFailed, setInstallFailed] = useState('');
  const [outcome, setOutcome] = useState('');

  useEffect(() => {
    let active = true;
    const timer = setTimeout(() => {
      void invoke<string | null>('update_outcome').then(value => {
        if (active && value) setOutcome(value);
      }).catch(() => {});
    }, 750);
    return () => {active = false; clearTimeout(timer);};
  }, []);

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
    if (checking.current || installing.current) return;
    checking.current = true;
    setOpenFailed(false);
    setInstallFailed('');
    setState({status: 'checking'});
    try {
      setState(await invoke<UpdateResult>('check_update'));
    } catch (error) {
      setState({status: 'error', message: errorMessage(error)});
    } finally {
      checking.current = false;
    }
  }

  async function install(tag: string) {
    if (installing.current || checking.current) return;
    installing.current = true;
    setOutcome('');
    setInstallFailed('');
    setProgress({stage: 'checking'});
    const channel = new Channel<Progress>(setProgress);
    try {
      await invoke('install_update', {tag, progress: channel});
      setProgress({stage: 'restarting'});
    } catch (error) {
      setProgress(undefined);
      setInstallFailed(installError(error));
      installing.current = false;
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

  return {version, state, openFailed, progress, installFailed, outcome, check, install, openRelease};
}

export default function UpdateSettings({active, updates}: {active: boolean; updates: ReturnType<typeof useUpdates>}) {
  const {version, state, openFailed, progress, installFailed, outcome, check, install, openRelease} = updates;
  const busy = state.status === 'checking' || Boolean(progress);
  const statusText = state.status === 'release'
    ? state.comparison === 'update_available' ? `Доступно обновление ${state.tag}.` : messages[state.comparison]
    : state.status === 'no_releases' ? 'Опубликованных стабильных выпусков пока нет.'
    : state.status === 'error' ? state.message
    : state.status === 'checking' ? 'Проверяем обновления…' : '';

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
      {outcome && <p className="update-outcome" role={outcome === 'installed' ? 'status' : 'alert'}>{outcomes[outcome]}</p>}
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
          <div className="update-actions">
            {state.comparison === 'update_available' && state.installable && (
              <button type="button" className="primary" aria-disabled={busy} onClick={() => void install(state.tag)}>
                <Download size={17} aria-hidden="true" />Установить обновление и перезапустить
              </button>
            )}
            <button type="button" onClick={() => void openRelease(state.tag)}>
              <ExternalLink size={17} aria-hidden="true" />Открыть выпуск на GitHub
            </button>
          </div>
          {state.comparison === 'update_available' && !state.installable &&
            <p className="muted">Установка из приложения для этого выпуска недоступна.</p>}
          {progress && <div className="update-progress">
            <div role="status">{installStages[progress.stage]}</div>
            {progress.stage === 'downloading' && <>
              <progress max={progress.total} value={progress.received} aria-label="Загрузка обновления"/>
              <span>{Math.floor(progress.received / progress.total * 100)} % · {mib(progress.received)} из {mib(progress.total)} МиБ</span>
            </>}
          </div>}
          {installFailed && <p role="alert">{installFailed}</p>}
          {openFailed && <p role="alert">Не удалось открыть страницу выпуска в браузере.</p>}
        </section>
      )}
    </section>
  );
}
