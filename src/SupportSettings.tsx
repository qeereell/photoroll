import {useEffect, useState} from 'react';
import {invoke, isTauri} from '@tauri-apps/api/core';
import './support-settings.css';

type SupportDraft = {email: string; body: string; telegram_username: string};
type Feedback = {message: string; manualCopy?: {label: string; value: string}};

export default function SupportSettings() {
  const [draft, setDraft] = useState<SupportDraft | null>(null);
  const [feedback, setFeedback] = useState<Feedback | null>(null);

  useEffect(() => {
    if (!isTauri()) return;
    let active = true;
    void invoke<SupportDraft>('support_draft').then(value => {
      if (active) setDraft(value);
    }).catch(() => {
      if (active) setFeedback({message: 'Не удалось загрузить контакты поддержки. Откройте вкладку ещё раз.'});
    });
    return () => {active = false;};
  }, []);

  async function openContact(channel: 'email' | 'telegram') {
    if (!draft) return;
    setFeedback(null);
    try {
      await invoke(channel === 'email' ? 'open_support_email' : 'open_support_telegram');
    } catch {
      setFeedback({message: channel === 'email'
        ? 'Не удалось открыть почту. Скопируйте адрес и шаблон для веб-почты.'
        : `Не удалось открыть Telegram. Найдите @${draft.telegram_username} в приложении.`});
    }
  }

  async function copy(value: string, label: string, success: string) {
    try {
      await navigator.clipboard.writeText(value);
      setFeedback({message: success});
    } catch {
      setFeedback({message: 'Не удалось скопировать. Выделите текст в поле и нажмите Ctrl+C.', manualCopy: {label, value}});
    }
  }

  return <section className="support-settings" aria-label="Обратная связь">
    {draft && <>
      <div className="support-actions">
        <button type="button" className="primary" onClick={() => void openContact('email')}>Нашли ошибку?</button>
        <button type="button" onClick={() => void openContact('telegram')}>Написать в Telegram</button>
      </div>
      <p>Откроется черновик письма. Для веб-почты скопируйте адрес и шаблон.</p>
      <div className="support-actions">
        <button type="button" onClick={() => void copy(draft.email, 'Адрес поддержки', 'Адрес скопирован.')}>Копировать адрес</button>
        <button type="button" onClick={() => void copy(draft.body, 'Шаблон письма', 'Шаблон скопирован.')}>Копировать шаблон</button>
      </div>
    </>}
    <div role="status">{feedback && <p>{feedback.message}</p>}</div>
    {feedback?.manualCopy && <textarea
      readOnly rows={feedback.manualCopy.value.includes('\n') ? 5 : 1}
      aria-label={feedback.manualCopy.label} value={feedback.manualCopy.value}
      onFocus={event => event.currentTarget.select()}
    />}
  </section>;
}
