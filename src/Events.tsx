import {useEffect,useMemo,useRef,useState} from 'react';
import {useVirtualizer} from '@tanstack/react-virtual';
import {ArrowLeft,CalendarDays,Plus,Trash2} from 'lucide-react';
import Dialog from './Dialog';
import {Tile} from './Gallery';
import {EventCover,PinButton,type PinModel} from './Pins';
import {api,fileName,readableError} from './api';
import type {Photo,PhotoEvent,EventPhoto} from './api';
import './events.css';

function EventCard({event,onClick}:{event:PhotoEvent;onClick:()=>void}){return <button type="button" className="event-card" onClick={onClick}><EventCover key={event.cover_id} id={event.cover_id}/><strong>{event.name}</strong><span>{event.photo_count} фото{event.first_day?` · ${event.first_day}${event.last_day&&event.last_day!==event.first_day?` — ${event.last_day}`:''}`:''}</span></button>}

export default function Events({onOpen,onError,onCreate,onAdd,initial,pins,onCurrentChange}:{initial?:PhotoEvent;pins:PinModel;onOpen:(p:Photo,id:number)=>void;onError:(s:string)=>void;onCreate:()=>void;onAdd:(id:number)=>void;onCurrentChange:(id:number|null)=>void}){
 const [items,setItems]=useState<PhotoEvent[]>([]),[current,setCurrent]=useState<PhotoEvent|null>(initial??null),[photos,setPhotos]=useState<EventPhoto[]>([]),[busy,setBusy]=useState(false),[dialog,setDialog]=useState<'rename'|'cover'|'delete'|null>(null),[name,setName]=useState(''),[offset,setOffset]=useState(0);
 const currentId=current?.id??null;
 useEffect(()=>{
   onCurrentChange(currentId);
   return ()=>onCurrentChange(null);
 },[currentId,onCurrentChange]);
 const scroll=useMemo(()=>({current:null as HTMLDivElement|null}),[]);
 const opening=useRef(0);
 async function refresh(){
   try{
     const all=await api.events();
     setItems(all);
     setCurrent(selected=>selected?all.find(e=>e.id===selected.id)??null:null);
   }catch(e){onError(readableError(e));}
 }
 useEffect(()=>{
   if(initial)void openEvent(initial);else void refresh();
   return ()=>{opening.current++;};
 },[]);
 async function openEvent(item:PhotoEvent){
   const request=++opening.current;
   setBusy(true);setCurrent(item);setPhotos([]);setOffset(0);
   try{
     const page=await api.eventPhotos(item.id,0,200);
     if(request===opening.current)setPhotos(page);
   }catch(e){if(request===opening.current)onError(readableError(e));}
   finally{if(request===opening.current)setBusy(false);}
 }
 function backToList(){opening.current++;setCurrent(null);setBusy(false);void refresh();}
 async function change(action:'rename'|'cover'|'delete',data:{name?:string;cover?:number}){if(!current)return;setBusy(true);try{await api.eventChange(action,{id:current.id,...data});setDialog(null);void pins.refresh();await refresh();if(action==='delete'){setCurrent(null);setPhotos([]);}else if(action==='cover')setCurrent({...current,cover_id:data.cover??null});}catch(e){onError(readableError(e));}finally{setBusy(false);}}
 const virtualizer=useVirtualizer({count:photos.length,getScrollElement:()=>scroll.current,estimateSize:()=>220,overscan:4});
 return <section className="events-page"><header className="events-heading">{current&&<button type="button" onClick={backToList}><ArrowLeft size={17}/>События</button>}<h1>{current?.name??'События'}</h1>{current?<div className="event-tools"><PinButton kind="event" id={current.id} model={pins}/><button onClick={()=>onAdd(current.id)}><Plus size={16}/>Добавить фотографии</button><button onClick={()=>{setName(current.name);setDialog('rename')}}>Переименовать</button><button onClick={()=>setDialog('cover')}>Выбрать обложку</button><button className="danger-button" onClick={()=>setDialog('delete')}><Trash2 size={16}/>Удалить событие</button></div>:<button className="primary" onClick={onCreate}><Plus size={17}/>Создать событие</button>}</header>
 {current?<><p className="event-meta">{current.photo_count} фото{current.first_day?` · ${current.first_day}${current.last_day&&current.last_day!==current.first_day?` — ${current.last_day}`:''}`:''}{current.places.length?` · ${current.places.join(', ')}`:''}{current.participants.length?` · ${current.participants.join(', ')}`:''}</p>{busy?<p role="status">Загружаем фотографии…</p>:photos.length?<div className="event-photo-scroll" ref={node=>{scroll.current=node;}}><div className="event-virtual" style={{height:virtualizer.getTotalSize()}}>{virtualizer.getVirtualItems().map(row=>{const p=photos[row.index];return <div className="event-photo-row" key={p.id} style={{transform:`translateY(${row.start}px)`}}><Tile photo={{id:p.id,path:p.path,size_bytes:0,modified_ns:'',content_revision:0,favorite:false,details:null}} onOpen={x=>onOpen(x,current.id)} onFavorite={()=>{}}/><span>{p.taken_at?.slice(0,10)??'Дата неизвестна'}</span><button type="button" onClick={()=>void change('cover',{cover:p.id})} aria-label={`Сделать обложкой ${fileName(p.path)}`}>Обложка</button><button type="button" onClick={async()=>{try{await api.eventChange('exclude',{id:current.id,photo:p.id});setPhotos(old=>old.filter(x=>x.id!==p.id));void pins.refresh();await refresh();}catch(e){onError(readableError(e));}}}>Исключить</button></div>;})}</div></div>:<div className="empty-state"><CalendarDays/><h2>В событии пока нет доступных фотографий</h2><p>Название и событие сохранены. Оригиналы остаются на своих местах.</p></div>}</>:items.length?<div className="event-list">{items.map(e=><EventCard key={e.id} event={e} onClick={()=>void openEvent(e)}/>)}</div>:<div className="empty-state"><CalendarDays/><h2>Создайте первое событие</h2><p>Выберите фотографии в ленте и сохраните их под названием.</p><button className="primary" onClick={onCreate}><Plus size={17}/>Создать событие</button></div>}
 {dialog&&current&&<Dialog title={dialog==='rename'?'Переименовать событие':dialog==='cover'?'Выбрать обложку':'Удалить событие?'} onClose={()=>setDialog(null)}><div className="event-dialog">{dialog==='rename'?<label>Название<input autoFocus maxLength={120} value={name} onChange={e=>setName(e.target.value)}/></label>:dialog==='cover'?<div className="cover-choices">{photos.map(p=><button key={p.id} onClick={()=>void change('cover',{cover:p.id})}>{fileName(p.path)}</button>)}</div>:<p>Будет удалена только запись события и её состав. Фотографии и исходные файлы сохранятся.</p>}</div><div className="dialog-actions">{dialog==='delete'?<button className="danger-button" disabled={busy} onClick={()=>void change('delete',{})}>Удалить событие</button>:dialog==='rename'?<button className="primary" disabled={busy||!name.trim()} onClick={()=>void change('rename',{name})}>Сохранить</button>:null}<button disabled={busy} onClick={()=>setDialog(null)}>Отмена</button></div></Dialog>}
 </section>;
}
