import { useCallback, useEffect, useState } from 'react';
import { Info, X } from 'lucide-react';
import Dialog from './Dialog';
import { api, formatBytes, readableError } from './api';
import type { StorageUsage } from './api';

export interface StorageSettingsProps {
  dataDirectory?: string;
  scanning?: boolean;
  onReset?: () => void;
}

export default function StorageSettings({ dataDirectory, scanning = false, onReset }: StorageSettingsProps) {
  const [usage, setUsage] = useState<StorageUsage | null>(null);
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [successMessage, setSuccessMessage] = useState<string | null>(null);
  const [showClearModal, setShowClearModal] = useState(false);
  const [showResetModal, setShowResetModal] = useState(false);

  const loadUsage = useCallback(async () => {
    try {
      setLoading(true);
      setError(null);
      const data = await api.storageUsage();
      setUsage(data);
    } catch (err) {
      setError(readableError(err));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void loadUsage();
  }, [loadUsage]);

  async function handleClearCache() {
    setBusy(true);
    setError(null);
    setSuccessMessage(null);
    try {
      const updated = await api.clearThumbnailCache();
      setUsage(updated);
      setShowClearModal(false);
      setSuccessMessage('Кэш миниатюр успешно очищен.');
    } catch (err) {
      setError(readableError(err));
    } finally {
      setBusy(false);
    }
  }

  async function handleResetData() {
    setBusy(true);
    setError(null);
    setSuccessMessage(null);
    try {
      const updated = await api.resetCatalogData();
      setUsage(updated);
      setShowResetModal(false);
      setSuccessMessage('Каталог и данные успешно сброшены.');
      onReset?.();
    } catch (err) {
      setError(readableError(err));
    } finally {
      setBusy(false);
    }
  }

  return (
    <>
      <div className="storage-notice">
        <Info size={18} aria-hidden="true" style={{ flexShrink: 0, marginTop: 1 }} />
        <div>
          <strong>Безопасность ваших файлов:</strong> Оригиналы ваших фотографий на диске остаются в полной сохранности и никогда не удаляются.
        </div>
      </div>

      <dl className="storage-cards">
        <div className="storage-card">
          <dt>Всего занято данными</dt>
          <dd id="stat-total" className="tabular-num">
            {usage ? formatBytes(usage.total_bytes) : '…'}
          </dd>
          <dd className="storage-card-desc">
            <small>Кэш миниатюр и базы данных</small>
          </dd>
        </div>
        <div className="storage-card">
          <dt>Кэш миниатюр</dt>
          <dd id="stat-thumbnails" className="tabular-num">
            {usage ? formatBytes(usage.thumbnail_cache_bytes) : '…'}
          </dd>
          <dd className="storage-card-desc">
            <small>Файлы предпросмотра (v2-*.jpg)</small>
          </dd>
        </div>
        <div className="storage-card">
          <dt>Базы данных каталога</dt>
          <dd id="stat-databases" className="tabular-num">
            {usage ? formatBytes(usage.database_bytes) : '…'}
          </dd>
          <dd className="storage-card-desc">
            <small>catalog.sqlite, faces.sqlite</small>
          </dd>
        </div>
      </dl>

      {dataDirectory && (
        <div className="storage-path-box">
          <div className="storage-path-label">Папка данных приложения:</div>
          <div className="storage-path" id="stat-datadir">
            {dataDirectory}
          </div>
        </div>
      )}

      {scanning && (
        <div id="scan-lock-warning" className="scan-active-warning">
          Очистка недоступна во время активного сканирования.
        </div>
      )}

      {error && !showResetModal && (
        <div className="error-banner-inline" role="alert">
          <span>{error}</span>
          <button
            type="button"
            className="icon-button compact"
            aria-label="Закрыть ошибку"
            onClick={() => setError(null)}
          >
            <X size={14} />
          </button>
        </div>
      )}

      {successMessage && (
        <div className="success-banner-inline" role="status">
          <span>{successMessage}</span>
          <button
            type="button"
            className="icon-button compact"
            aria-label="Закрыть уведомление"
            onClick={() => setSuccessMessage(null)}
          >
            <X size={14} />
          </button>
        </div>
      )}

      <div className="storage-actions">
        <div className="storage-action-row">
          <div className="storage-action-desc">
            <h4>Очистить кэш миниатюр</h4>
            <p>
              Удаляет файлы предпросмотра. Каталог, лица и избранное сохраняются. Миниатюры создадутся заново при просмотре.
            </p>
          </div>
          <button
            type="button"
            id="btn-trigger-clear-cache"
            onClick={() => setShowClearModal(true)}
            disabled={busy || scanning || loading}
          >
            Очистить кэш
          </button>
        </div>

        <div className="storage-action-row">
          <div className="storage-action-desc">
            <h4>Полный сброс каталога и данных</h4>
            <p>
              Удаляет подключённые папки из каталога, результаты сканирования, отметки людей и кэш миниатюр.
            </p>
          </div>
          <button
            type="button"
            id="btn-trigger-reset-data"
            className="danger-button"
            onClick={() => { setError(null); setShowResetModal(true); }}
            disabled={busy || scanning || loading}
          >
            Полный сброс
          </button>
        </div>
      </div>

      {showClearModal && (
        <Dialog
          title="Очистить кэш миниатюр?"
          onClose={() => !busy && setShowClearModal(false)}
          className="storage-confirm-dialog"
        >
          <div className="dialog-content-body" id="modal-clear-cache">
            <p>
              Будут удалены все созданные миниатюры и файлы быстрого предпросмотра
              {usage ? ` (${formatBytes(usage.thumbnail_cache_bytes)})` : ''}.
            </p>
            <p style={{ marginTop: 8 }}>
              При следующем просмотре фотографий миниатюры будут генерироваться заново, что может занять некоторое время.
            </p>
            <div className="storage-safe-notice">
              ✓ Оригиналы ваших фотографий на диске останутся в полной сохранности и не будут затронуты.
            </div>
          </div>
          <div className="dialog-actions">
            <button
              type="button"
              id="modal-clear-cache-cancel"
              onClick={() => setShowClearModal(false)}
              disabled={busy}
            >
              Отмена
            </button>
            <button
              type="button"
              id="modal-clear-cache-confirm"
              className="primary"
              onClick={handleClearCache}
              disabled={busy}
            >
              {busy ? 'Очистка…' : 'Очистить кэш'}
            </button>
          </div>
        </Dialog>
      )}

      {showResetModal && (
        <Dialog
          title="Полный сброс каталога и данных?"
          onClose={() => !busy && setShowResetModal(false)}
          className="storage-confirm-dialog"
        >
          <div className="dialog-content-body" id="modal-reset-data">
            <div className="dialog-warning-callout">
              ⚠️ Внимание: необратимое действие!
            </div>
            <p style={{ marginTop: 12 }}>
              Будут безвозвратно удалены базы данных каталога, найденные лица, персоны, отметки избранного и весь кэш миниатюр.
            </p>
            <p style={{ marginTop: 8 }}>
              Папки можно будет подключить заново. Настройки приложения сохранятся.
            </p>
            <div className="storage-safe-notice" style={{ marginTop: 12, fontWeight: 600 }}>
              ✓ Ваши исходные файлы и папки фотографий на диске останутся полностью нетронутыми.
            </div>
            {error && <div className="error-banner-inline" role="alert">{error}</div>}
          </div>
          <div className="dialog-actions">
            <button
              type="button"
              id="modal-reset-data-cancel"
              onClick={() => setShowResetModal(false)}
              disabled={busy}
            >
              Отмена
            </button>
            <button
              type="button"
              id="modal-reset-data-confirm"
              className="danger-button"
              onClick={handleResetData}
              disabled={busy}
            >
              {busy ? 'Сброс…' : 'Сбросить данные'}
            </button>
          </div>
        </Dialog>
      )}
    </>
  );
}
