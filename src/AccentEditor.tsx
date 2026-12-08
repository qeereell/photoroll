import {useRef,useState} from 'react';
import {api,readableError} from './api';
import {accentTokens,defaultAccent,parseColor} from './appearance';
import type {Accent} from './appearance';

export default function AccentEditor({saved,theme,onSaved}:{saved:Accent;theme:'light'|'dark';onSaved:(a:Accent)=>void}){
  const editor=useRef<HTMLElement>(null);
  const [draft,setDraft]=useState<Accent>(saved),[fields,setFields]=useState<string[]>(saved.colors),[angle,setAngle]=useState(String(saved.angle));
  const [busy,setBusy]=useState(false),[error,setError]=useState(''),[message,setMessage]=useState('');
  const valid=fields.slice(0,draft.mode==='gradient'?2:1).every(v=>parseColor(v)!==null)&&(draft.mode!=='gradient'||(/^\d{1,3}$/.test(angle)&&Number(angle)<=360));
  const dirty=JSON.stringify(draft)!==JSON.stringify(saved)||fields.some((v,i)=>parseColor(v)!==saved.colors[i])||Number(angle)!==saved.angle||!valid;
  function focusMode(){requestAnimationFrame(()=>editor.current?.querySelector<HTMLInputElement>('input[name=accent-mode]:checked,input[name=accent-mode]')?.focus());}
  function restore(a:Accent){setDraft(a);setFields(a.colors);setAngle(String(a.angle));setError('');setMessage('');focusMode();}
  function color(index:number,value:string){setFields(old=>old.map((v,i)=>i===index?value:v));const parsed=parseColor(value);if(parsed)setDraft(a=>({...a,colors:a.colors.map((c,i)=>i===index?parsed:c) as [string,string]}));setMessage('');}
  async function apply(){if(!valid||busy)return;setBusy(true);setError('');setMessage('');try{await api.setting('accent',JSON.stringify(draft));onSaved(draft);setFields(draft.colors);setMessage('Акцент сохранён');}catch(e){setError('Не удалось сохранить акцент. Прежний акцент сохранён. '+readableError(e));}finally{setBusy(false);focusMode();}}
  return <section ref={editor} className="accent-editor" aria-labelledby="accent-title"><h3 id="accent-title">Акцент</h3><p id="accent-help">Любой цвет или градиент из двух цветов. Предпросмотр ниже; приложение изменится после применения.</p>
    <fieldset disabled={busy} className="accent-fields"><legend className="sr-only">Редактор акцента</legend><div className="accent-modes">{(['solid','gradient'] as const).map(mode=><label key={mode}><input type="radio" name="accent-mode" value={mode} checked={draft.mode===mode} onChange={()=>{setDraft(a=>({...a,mode}));setMessage('');}}/>{mode==='solid'?'Сплошной цвет':'Градиент'}</label>)}</div>
    {draft.mode==='default'?<p>Стандартный синий акцент. Выберите режим, чтобы задать свой.</p>:<div className="accent-colors">{fields.slice(0,draft.mode==='gradient'?2:1).map((value,index)=><div className="accent-color" key={index}><label htmlFor={`accent-color-${index}`}>{draft.mode==='gradient'?`Цвет ${index+1}`:'Цвет'}</label><div><input type="color" name={`accent-palette-${index}`} aria-label={`Палитра ${index+1}`} value={draft.colors[index]} onChange={e=>color(index,e.target.value)}/><input id={`accent-color-${index}`} name={`accent-color-${index}`} value={value} spellCheck={false} aria-invalid={!parseColor(value)} aria-describedby={`accent-format-${index}`} onChange={e=>color(index,e.target.value)}/></div><small id={`accent-format-${index}`}>{parseColor(value)?'HEX #A13F8C или RGB 161, 63, 140':'Введите полный HEX или RGB от 0 до 255'}</small></div>)}</div>}
    {draft.mode==='gradient'&&<label className="accent-angle">Угол, °<input type="number" name="accent-angle" min="0" max="360" step="1" value={angle} aria-invalid={!/^\d{1,3}$/.test(angle)||Number(angle)>360} onChange={e=>{setAngle(e.target.value);const n=Number(e.target.value);if(/^\d{1,3}$/.test(e.target.value)&&n<=360)setDraft(a=>({...a,angle:n}));setMessage('');}}/><small>0° — вверх · 90° — вправо · 180° — вниз</small></label>}
    <div className="accent-preview" style={accentTokens(draft,theme)} aria-label="Предпросмотр акцента"><div className="accent-swatch"/><div className="accent-examples"><button type="button" className="primary">Основная кнопка</button><button type="button" className="accent-selected" aria-pressed="true">✓ Выбрано</button><button type="button" className="primary" disabled>Недоступно</button></div></div>
    <p className="accent-note">На контрастном градиенте у подписи появится подложка для читаемости. Цвета фотографий не меняются.</p>
    <div className="accent-actions"><button type="button" onClick={()=>restore(defaultAccent)}>Стандартный синий</button><button type="button" disabled={!dirty} onClick={()=>restore(saved)}>Отменить правку</button><button type="button" className="primary" disabled={!valid||!dirty} onClick={()=>void apply()}>{busy?'Сохраняем…':'Применить акцент'}</button></div></fieldset>
    <p className="accent-feedback" role={error?'alert':'status'}>{error||message||'Закрытие настроек или переход в другой раздел отменяет несохранённую правку.'}</p>
  </section>;
}
