import {useEffect,useState} from 'react';
import {Pause,Play} from 'lucide-react';
import {api,readableError} from './api';
import type {FaceState} from './api';

const labels:Record<string,string>={idle:'Анализ ещё не запускался',starting:'Готовим очередь…',running:'Анализируем лица…',pausing:'Завершаем текущий шаг…',paused:'Анализ на паузе',cancelling:'Останавливаем анализ…',cancelled:'Анализ остановлен',interrupted:'Предыдущий анализ прерван',completed:'Анализ завершён',partial:'Анализ завершён с ошибками',failed:'Не удалось выполнить анализ'};
const active=(status:string)=>['starting','running','pausing','paused','cancelling'].includes(status);
const nf=new Intl.NumberFormat('ru-RU');

export function useFaceAnalysis(){
  const [state,setState]=useState<FaceState|null>(null);
  const [error,setError]=useState('');
  const [pollError,setPollError]=useState('');
  const [pending,setPending]=useState(false);
  useEffect(()=>{
    let live=true;let timer:ReturnType<typeof setTimeout>;
    async function poll(){try{const value=await api.faceStatus();if(live){setState(value);setPollError('');}}catch(error){if(live)setPollError(readableError(error));}finally{if(live)timer=setTimeout(poll,750);}}
    void poll();return()=>{live=false;clearTimeout(timer);};
  },[]);
  async function action(value:'start'|'pause'|'resume'|'cancel'){
    setPending(true);setError('');
    try{await (value==='start'?api.startFaces():api.controlFaces(value));setState(await api.faceStatus());}
    catch(error){setError(readableError(error));}finally{setPending(false);}
  }
  return {state,error:error||pollError,pending,action};
}
type Model=ReturnType<typeof useFaceAnalysis>;

export function FaceSummary({model,onOpen}:{model:Model;onOpen:()=>void}){
  const p=model.state?.progress;
  if(!p||p.status==='idle')return null;
  return <section className="scan-status face-summary" aria-label="Ход анализа лиц">
    <button type="button" className="text-button" onClick={onOpen}>{labels[p.status]||p.status}</button>
    <small>{nf.format(p.processed)} из {nf.format(p.total)} фото{p.errors?` · Ошибок: ${nf.format(p.errors)}`:''}</small>
    {model.error&&<small className="face-error" role="alert">{model.error}</small>}
    {active(p.status)&&<div className="scan-actions"><button type="button" disabled={model.pending||['pausing','cancelling'].includes(p.status)} onClick={()=>void model.action(p.status==='paused'?'resume':'pause')}>{p.status==='paused'?<Play size={16}/>:<Pause size={16}/>} {p.status==='paused'?'Продолжить':'Пауза'}</button><button type="button" disabled={model.pending||p.status==='cancelling'} onClick={()=>void model.action('cancel')}>Остановить</button></div>}
  </section>;
}

export function FaceSettings({model,onOpenSection}:{model:Model;onOpenSection?:()=>void}){
  const {state,error,pending,action}=model;const p=state?.progress;
  const running=!!p&&active(p.status);
  return <section className="settings-content face-settings" role="tabpanel" id="settings-analysis-panel" aria-labelledby="settings-analysis-tab">
    <div style={{display:'flex',justifyContent:'space-between',alignItems:'center',gap:16,flexWrap:'wrap'}}>
      <h3>Локальный анализ лиц</h3>
      {onOpenSection&&<button type="button" onClick={onOpenSection} style={{fontSize:12,padding:'4px 8px',minHeight:30}}>Открыть очередь сканирования →</button>}
    </div>
    <p>Обрабатывает фотографии из всех подключённых папок. Готовые результаты сохраняются; неизменившиеся снимки пропускаются при следующем запуске.</p>
    <p>Оригиналы остаются на месте. Имена и принадлежность найденных лиц можно подтвердить в разделе «Люди».</p>
    {!state?<p role="status">{error||'Проверяем компоненты…'}</p>:<>
      {!state.assets.available&&<div className="face-missing"><h4>Компоненты анализа не найдены</h4><p>Откройте полную сборку Photo Roll с папкой face-assets рядом с приложением. Галерея доступна и без анализа.</p><details><summary>Какие файлы отсутствуют</summary><p className="file-path">{state.assets.directory}</p><ul>{state.assets.missing.map(name=><li key={name}>{name}</li>)}</ul></details></div>}
      <div className="face-progress"><p role="status">{labels[p!.status]||p!.status}</p>
        <progress aria-label="Обработанные фотографии" max={Math.max(1,p!.total)} value={p!.processed}/>
        <p>{nf.format(p!.processed)} из {nf.format(p!.total)} фото</p>
        <dl><div><dt>Новых анализов</dt><dd>{nf.format(p!.analyzed)}</dd></div><div><dt>Из сохранённых</dt><dd>{nf.format(p!.cached)}</dd></div><div><dt>Кандидатов лиц</dt><dd>{nf.format(p!.faces)}</dd></div><div><dt>Ошибок</dt><dd>{nf.format(p!.errors)}</dd></div></dl>
      </div>
      <div className="help-actions">{running?<><button type="button" disabled={pending||['pausing','cancelling'].includes(p!.status)} onClick={()=>void action(p!.status==='paused'?'resume':'pause')}>{p!.status==='paused'?<Play size={16}/>:<Pause size={16}/>} {p!.status==='paused'?'Продолжить':'Пауза'}</button><button type="button" disabled={pending||p!.status==='cancelling'} onClick={()=>void action('cancel')}>Остановить</button></>:<button type="button" className="primary" disabled={pending||!state.assets.available} onClick={()=>void action('start')}>{pending?'Запускаем…':p!.status==='idle'?'Начать анализ':'Запустить снова'}</button>}</div>
      <p className="muted">Щадящий режим: один снимок за раз. Пауза и остановка действуют после текущего шага. После закрытия приложения запустите анализ снова — готовые результаты сохранятся.</p>
      {!!p!.issues.length&&<details className="face-issues"><summary>Последние ошибки ({p!.issues.length})</summary><ul>{p!.issues.map((issue,index)=><li key={index}>{issue}</li>)}</ul><p>Если файлы изменились, обновите подключённые папки перед повторным анализом.</p></details>}
    </>}
    {error&&state&&<p className="face-error" role="alert">{error}</p>}
  </section>;
}
