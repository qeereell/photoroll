import {useEffect, useState} from 'react';
import {api, readableError} from './api';
import type {MemoryDay} from './api';
import {EventCover} from './Pins';
import './memories.css';

function localDay(now: Date) {
  return [String(now.getFullYear()).padStart(4, '0'),
    String(now.getMonth()+1).padStart(2,'0'), String(now.getDate()).padStart(2,'0')].join('-');
}

function useLocalDay() {
  const [day, setDay] = useState(() => localDay(new Date()));
  useEffect(() => {
    let timer: ReturnType<typeof setTimeout>;
    function refresh() {
      clearTimeout(timer);
      const now = new Date();
      setDay(localDay(now));
      const midnight = new Date(now);
      midnight.setHours(24,0,0,0);
      timer = setTimeout(refresh, midnight.getTime() - now.getTime());
    }
    refresh();
    window.addEventListener('focus', refresh);
    document.addEventListener('visibilitychange', refresh);
    return () => {
      clearTimeout(timer);
      window.removeEventListener('focus', refresh);
      document.removeEventListener('visibilitychange', refresh);
    };
  }, []);
  return day;
}

const forms = new Intl.PluralRules('ru');
export function memoryAge(years:number) {
  const form = forms.select(years);
  return years + ' ' + (form === 'one' ? 'год' : form === 'few' ? 'года' : 'лет') + ' назад';
}

export default function Memories({revision,onOpen}:{revision:number;onOpen:(item:MemoryDay)=>void}) {
  const day = useLocalDay();
  const [result,setResult] = useState<{day:string;items:MemoryDay[];error?:string}>();
  const [retry,setRetry] = useState(0);
  useEffect(() => {
    let active = true;
    api.memoryDays(day).then(items => {
      if (active) setResult({day,items});
    }).catch(error => {
      if (active) setResult({day,items:[],error:readableError(error)});
    });
    return () => { active = false; };
  }, [day, revision, retry]);

  if (result?.day !== day) return <p role="status">Ищем воспоминания…</p>;
  if (result.error) return <div role="alert">Не удалось загрузить воспоминания. {result.error} <button onClick={()=>setRetry(n=>n+1)}>Повторить</button></div>;
  if (!result.items.length) return null;
  return <section className="memory-row" aria-label="В этот день">
    <h2>В этот день</h2>
    <div className="memory-strip">{result.items.map(item =>
      <button key={item.day} onClick={()=>onOpen(item)}>
        <span className="memory-cover"><EventCover key={item.cover_id+':'+item.cover_revision} id={item.cover_id}/></span>
        <span><strong>{memoryAge(item.years)}</strong><small>{item.day.slice(0,4)} · {item.count.toLocaleString('ru-RU')} фото</small></span>
      </button>)}</div>
  </section>;
}
