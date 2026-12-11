import {useEffect,useRef,useState} from 'react';
import {invoke} from '@tauri-apps/api/core';
import {FolderHeart} from 'lucide-react';
import Dialog from './Dialog';
import {readableError} from './api';
import type {Filters} from './GalleryFilters';
import './smart-folders.css';

interface Reference {id:number;label:string}
export interface SmartRules {search:string;favorite_only:boolean;root:Reference|null;people:Reference[];people_epoch:string|null;year:number|null;month:number|null;place:Reference|null;camera:string|null}
export interface SmartFolder {version:1;id:string;revision:number;name:string;rules:SmartRules;issues:string[]}
type Change={action:'create';name:string;rules:SmartRules}|{action:'update';id:string;revision:number;rules:SmartRules}|{action:'rename';id:string;revision:number;name:string}|{action:'delete';id:string;revision:number};
export const smartApi={list:()=>invoke<SmartFolder[]>('smart_folder_list'),change:(change:Change)=>invoke<SmartFolder|null>('smart_folder_change',{change})};
const signature=(r:SmartRules)=>JSON.stringify({...r,people:r.people.map(p=>p.id).sort((a,b)=>a-b),place:r.place?.id??null});
const hasRules=(r:SmartRules)=>!!(r.search.trim()||r.favorite_only||r.root||r.people.length||r.year||r.place||r.camera);
export function rulesFilters(r:SmartRules):Filters {return {year:r.year,month:r.month,people:r.people.map(p=>({id:p.id,name:p.label})),place:r.place?{value:String(r.place.id),label:r.place.label,count:0}:null,camera:r.camera?{value:r.camera,label:r.camera,count:0}:null};}

export function useSmartFolders(context:{filters:Filters;search:string;favoriteOnly:boolean;root:Reference|null;revision:string;apply:(rules:SmartRules)=>void}) {
 const [folders,setFolders]=useState<SmartFolder[]>([]),[selected,setSelected]=useState<SmartFolder|null>(null),[epoch,setEpoch]=useState<string|null>(null);
 const [loading,setLoading]=useState(true),[loadError,setLoadError]=useState(''),[retry,setRetry]=useState(0),[pending,setPending]=useState(false),[error,setError]=useState('');
 const [dialog,setDialog]=useState<'create'|'rename'|'delete'|null>(null),[name,setName]=useState(''),[notice,setNotice]=useState('');
 const [leaving,setLeaving]=useState(false);const next=useRef<(()=>void)|null>(null),sequence=useRef(0),locked=useRef(false);
 const {filters}=context;
 const root=context.root&&!context.root.label&&selected?.rules.root?.id===context.root.id?selected.rules.root:context.root;
 const rules:SmartRules={search:context.search.trim(),favorite_only:context.favoriteOnly,root,people:filters.people.map(p=>({id:p.id,label:p.name})),people_epoch:filters.people.length?epoch:null,year:filters.year,month:filters.month,place:filters.place?{id:Number(filters.place.value),label:filters.place.label}:null,camera:filters.camera?.value??null};
 const dirty=!!selected&&signature(rules)!==signature(selected.rules);
 useEffect(()=>{if(!filters.people.length)setEpoch(null);},[filters.people.length]);
 useEffect(()=>{
  let active=true;
  const request=++sequence.current;
  // Keep the current sidebar visible while catalog changes are resolved.
  smartApi.list().then(items=>{
   if(!active||request!==sequence.current)return;
   setFolders(items);setLoadError('');setLoading(false);
  }).catch(e=>{
   if(!active||request!==sequence.current)return;
   setLoadError(readableError(e));setLoading(false);
  });
  return()=>{active=false;};
 },[context.revision,retry]);
 function apply(folder:SmartFolder){setSelected(folder);setEpoch(folder.rules.people_epoch);context.apply(folder.rules);setNotice('');setError('');}
 function leave(action:()=>void){if(pending)return;if(dirty){next.current=()=>{setSelected(null);setEpoch(null);setNotice('');action();};setLeaving(true);}else{setSelected(null);setEpoch(null);setNotice('');action();}}
 function open(folder:SmartFolder){if(pending)return;const action=()=>apply(folder);if(dirty){next.current=action;setLeaving(true);}else action();}
 async function change(change:Change,success:string){
  if(locked.current)return;locked.current=true;setPending(true);setError('');++sequence.current;
  try{
   const written=await smartApi.change(change);
   setDialog(null);setNotice(success);
   if(written){setFolders(items=>[...items.filter(f=>f.id!==written.id),written]);if(change.action==='rename')setSelected(written);else apply(written);}
   else if(change.action==='delete'){setFolders(items=>items.filter(f=>f.id!==change.id));setSelected(null);setEpoch(null);}
   setNotice(success);
   const request=++sequence.current;
   try{const items=await smartApi.list();if(request===sequence.current){setFolders(items);setLoadError('');setLoading(false);}}
   catch(e){if(request===sequence.current){setLoadError(`Изменение сохранено. Не удалось обновить список: ${readableError(e)}`);setLoading(false);}}
  }catch(e){setError(readableError(e));setRetry(n=>n+1);}
  finally{locked.current=false;setPending(false);}
 }
 return {folders,selected,rules,dirty,loading,loadError,pending,error,dialog,name,notice,leaving,
  retry:()=>setRetry(n=>n+1),open,leave,
  cancel:()=>{if(selected&&!pending)apply(selected);},
  reselectPeople:()=>{setEpoch(null);context.apply({...rules,people:[],people_epoch:null});},
  reset:()=>{++sequence.current;setSelected(null);setEpoch(null);setFolders([]);setLoading(true);setLoadError('');setNotice('');setError('');setRetry(n=>n+1);},
  selectDialog:(value:'create'|'rename'|'delete')=>{setError('');setName(value==='rename'?selected?.name??'':'');setDialog(value);},
  closeDialog:()=>{if(!pending)setDialog(null);},setName,
  save:()=>{if(selected)void change({action:'update',id:selected.id,revision:selected.revision,rules},'Условия Smart-папки сохранены.');},
  submit:()=>{if(dialog==='create')void change({action:'create',name,rules},'Smart-папка создана.');else if(selected&&dialog==='rename')void change({action:'rename',id:selected.id,revision:selected.revision,name},'Название сохранено.');else if(selected&&dialog==='delete')void change({action:'delete',id:selected.id,revision:selected.revision},'Smart-папка удалена. Фотографии сохранены.');},
  confirmLeave:()=>{setLeaving(false);next.current?.();next.current=null;},cancelLeave:()=>{setLeaving(false);next.current=null;},
 };
}
type Model=ReturnType<typeof useSmartFolders>;
export function SmartSidebar({model}:{model:Model}) {return <section className="folder-list smart-sidebar" aria-label="Smart-папки"><h2>Smart-папки</h2>{model.loading&&!model.folders.length?<p role="status">Загружаем подборки…</p>:null}{model.loadError?<div role="alert"><p>{model.loadError}</p><button type="button" onClick={model.retry}>Повторить загрузку</button></div>:null}{model.folders.map(f=><button type="button" key={f.id} disabled={model.pending} data-smart-folder={f.id} aria-current={model.selected?.id===f.id?'page':undefined} title={f.name} onClick={()=>model.open(f)}><FolderHeart size={18}/><span>{f.name}</span>{f.issues.length>0&&<small aria-label="Нужно проверить условия">!</small>}</button>)}{!model.loading&&!model.loadError&&!model.folders.length&&<p>Сохраните фильтры, чтобы быстро вернуться к подборке.</p>}</section>;}

function RuleSummary({rules:r}:{rules:SmartRules}) {return <ul className="smart-summary" aria-label="Сохраняемые условия">{r.search&&<li>Имя файла или путь содержит: «{r.search}»</li>}{r.favorite_only&&<li>Только избранное</li>}{r.root&&<li>Папка-источник: {r.root.label}</li>}{r.people.length>0&&<li>Вместе на одном фото: {r.people.map(p=>p.label).join(', ')}</li>}{r.year&&<li>Период: {r.month?`${String(r.month).padStart(2,'0')}.`:''}{r.year}</li>}{r.place&&<li>Место: {r.place.label}</li>}{r.camera&&<li>Камера: {r.camera}</li>}</ul>;}

export function SmartToolbar({model:m,onRootClear,onFavoriteClear}:{model:Model;onRootClear:()=>void;onFavoriteClear:()=>void}) {
 return <section className="smart-toolbar" aria-label="Управление Smart-папкой">
  <div className="smart-actions">{m.selected?<><span role="status">{m.dirty?'Есть несохранённые изменения':'Условия сохранены'}</span><button type="button" disabled={!m.dirty||m.pending||!hasRules(m.rules)} onClick={m.save}>{m.pending?'Сохраняем…':'Сохранить условия'}</button><button type="button" disabled={!m.dirty||m.pending} onClick={m.cancel}>Отменить изменения</button><button type="button" disabled={m.pending} onClick={()=>m.selectDialog('rename')}>Переименовать</button><button type="button" disabled={m.pending} onClick={()=>m.selectDialog('delete')}>Удалить подборку</button></>:null}<button type="button" disabled={m.pending||m.loading||!!m.loadError||!hasRules(m.rules)} title={!hasRules(m.rules)?'Выберите хотя бы один фильтр, поиск, источник или избранное':undefined} onClick={()=>m.selectDialog('create')}>Сохранить как Smart-папку</button></div>
  {!m.selected&&!hasRules(m.rules)&&<p className="smart-hint">Для Smart-папки выберите фильтры, поиск, папку-источник или избранное.</p>}
  <div className="smart-scope">{m.rules.root&&<button type="button" disabled={m.pending} className="filter-chip" title={m.rules.root.label} onClick={onRootClear}>Источник: {m.rules.root.label.split(/[\\/]/).at(-1)} · убрать</button>}{m.rules.favorite_only&&<button type="button" disabled={m.pending} className="filter-chip" onClick={onFavoriteClear}>Только избранное · убрать</button>}</div>
  {m.selected?.issues.length? <div className="smart-problems" role="alert"><p>{m.selected.issues.join(' ')}</p><p>Исходные условия остаются в подборке. Уберите недоступное условие и выберите его заново, затем сохраните изменения.</p>{m.rules.people.length>0&&<button type="button" disabled={m.pending} onClick={m.reselectPeople}>Выбрать людей заново</button>}</div>:null}
  {m.error&&!m.dialog&&<p role="alert" className="smart-error">{m.error}</p>}{m.notice&&<p role="status" className="smart-hint">{m.notice}</p>}
 </section>;
}

export function SmartDialogs({model:m}:{model:Model}) {return <>
  {m.dialog&&<Dialog title={m.dialog==='create'?'Новая Smart-папка':m.dialog==='rename'?'Переименовать Smart-папку':'Удалить Smart-папку?'} onClose={m.closeDialog} className="smart-dialog"><form onSubmit={e=>{e.preventDefault();if(!m.pending&&(m.dialog==='delete'||m.name.trim()))m.submit();}}><div className="smart-dialog-body">{m.dialog==='delete'?<p>Удалить подборку «{m.selected?.name}»? Фотографии, избранное и исходные папки сохранятся.</p>:<div className="smart-name"><label htmlFor="smart-folder-name">Название</label><input id="smart-folder-name" autoFocus name="smart-name" maxLength={120} value={m.name} onChange={e=>m.setName(e.target.value)} disabled={m.pending} required aria-describedby="smart-name-help"/><span id="smart-name-help">От 1 до 120 символов</span></div>}{m.dialog==='create'&&<><p>Подборка будет обновляться по этим условиям:</p><RuleSummary rules={m.rules}/></>}{m.error&&<p className="smart-error" role="alert">{m.error}</p>}</div><div className="dialog-actions"><button type="button" disabled={m.pending} onClick={m.closeDialog}>Отмена</button><button type="submit" className={m.dialog==='delete'?'danger-button':'primary'} disabled={m.pending||(m.dialog!=='delete'&&!m.name.trim())}>{m.pending?'Сохраняем…':m.dialog==='delete'?'Удалить подборку':'Сохранить'}</button></div></form></Dialog>}
  {m.leaving&&<Dialog title="Выйти без сохранения?" onClose={m.cancelLeave} className="smart-dialog"><div className="smart-dialog-body"><p>Условия открытой Smart-папки изменены. Сохранённые правила останутся прежними.</p></div><div className="dialog-actions"><button type="button" onClick={m.cancelLeave}>Вернуться к изменениям</button><button type="button" onClick={m.confirmLeave}>Выйти без сохранения</button></div></Dialog>}
 </>;}
