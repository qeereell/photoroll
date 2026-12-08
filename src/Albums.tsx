import {useEffect, useState} from 'react';
import {ArrowLeft, Images, Plus} from 'lucide-react';
import Gallery from './Gallery';
import Dialog from './Dialog';
import {api, assetUrl, readableError} from './api';
import type {Album, Photo} from './api';
import './events.css';

export const albumQuery = (id: number|null) => ({
  album_id:id, search:'', favorite_only:false, oldest_first:false, root_id:null, group_similar:false
});

function AlbumCard({album, open}:{album:Album;open:()=>void}) {
  const [cover,setCover]=useState('');
  useEffect(()=>{
    let active=true;
    setCover('');
    if(album.cover_id) api.preview(album.cover_id,512).then(p=>{if(active)setCover(assetUrl(p.path));}).catch(()=>{});
    return ()=>{active=false;};
  },[album.cover_id]);
  return <button className="event-card" onClick={open}>
    {cover?<img src={cover} alt="" onError={()=>setCover('')}/>:<Images/>}
    <strong>{album.name}</strong><span>{album.photo_count} фото</span>
  </button>;
}

export function AlbumPicker({ids,onClose,onSaved}:{ids:number[];onClose:()=>void;onSaved:(id:number)=>void}) {
  const [albums,setAlbums]=useState<Album[]>([]),[destination,setDestination]=useState('');
  const [name,setName]=useState(''),[busy,setBusy]=useState(false),[error,setError]=useState('');
  useEffect(()=>{let active=true;if(ids.length)api.albums().then(rows=>{if(active)setAlbums(rows);}).catch(e=>{if(active)setError(readableError(e));});return ()=>{active=false};},[ids]);
  return <Dialog title={ids.length?'Добавить в альбом':'Создать альбом'} onClose={()=>{if(!busy)onClose();}}>
    <form onSubmit={async e=>{
      e.preventDefault();if(busy)return;setBusy(true);setError('');
      try{const id=destination?await api.albumChange('add',{id:Number(destination),ids}):await api.albumChange('create',{name,ids});onSaved(id);}
      catch(e){setError(readableError(e));setBusy(false);}
    }}>
      <div className="event-dialog">
        {albums.length>0&&<label>Альбом<select value={destination} onChange={e=>setDestination(e.target.value)}><option value="">Новый альбом</option>{albums.map(a=><option value={a.id} key={a.id}>{a.name}</option>)}</select></label>}
        {!destination&&<label>Название<input autoFocus required maxLength={120} value={name} onChange={e=>setName(e.target.value)}/></label>}
        {ids.length>0&&<p>Выбрано фото: {ids.length}</p>}{error&&<p role="alert">{error}</p>}
      </div>
      <div className="dialog-actions"><button type="button" disabled={busy} onClick={onClose}>Отмена</button>
      <button className="primary" disabled={busy||(!destination&&!name.trim())}>{destination?'Добавить':'Создать альбом'}</button></div>
    </form>
  </Dialog>;
}

interface Props {
  id:number|null; onSelect:(id:number|null)=>void;revision:number;size:number;
  onOpen:(photo:Photo,id:number)=>void;onError:(message:string)=>void;
}

export default function Albums({id,onSelect,revision,size,onOpen,onError}:Props) {
  const [items,setItems]=useState<Album[]>([]),[version,setVersion]=useState(0);
  const [dialog,setDialog]=useState<'create'|'rename'|'delete'|null>(null),[name,setName]=useState('');
  const [adding,setAdding]=useState(false),[busy,setBusy]=useState(false),[error,setError]=useState('');
  const current=items.find(a=>a.id===id);
  useEffect(()=>{let active=true;api.albums().then(rows=>{if(active)setItems(rows);}).catch(e=>{if(active)onError(readableError(e));});return ()=>{active=false;};},[revision,version,id,onError]);
  async function change(action:'rename'|'delete'|'exclude'|'cover'|'add',ids:number[]=[],success?:()=>void){
    if(!current||busy)return;
    setBusy(true);setError('');
    try{
      await api.albumChange(action,{id:current.id,name,ids});
      success?.();setDialog(null);if(action==='delete')onSelect(null);
      setVersion(n=>n+1);
    }catch(e){setError(readableError(e));}finally{setBusy(false);}
  }
  const back=()=>{setError('');if(adding)setAdding(false);else onSelect(null);};
  return <section className="events-page"><header className="events-heading">
    {current&&<button onClick={back}><ArrowLeft size={17}/>{adding?current.name:'Все альбомы'}</button>}
    <h1>{adding?'Добавить фотографии':current?.name??'Альбомы'}</h1>
    {current&&!adding?<div className="event-tools">
      <button onClick={()=>setAdding(true)}><Plus size={16}/>Добавить фотографии</button>
      <button onClick={()=>{setName(current.name);setError('');setDialog('rename');}}>Переименовать</button>
      <button onClick={()=>{setError('');setDialog('delete');}}>Удалить альбом</button>
    </div>:!current&&<button className="primary" onClick={()=>setDialog('create')}><Plus size={17}/>Создать альбом</button>}
  </header>
  {error&&!dialog&&<p role="alert">{error}</p>}
  {current?<><p className="event-meta">{adding?'Выберите фотографии для альбома «'+current.name+'»':current.photo_count+' фото'+(current.photo_count?' · Нажмите «Выбрать», чтобы сменить обложку или исключить фотографии.':'')}</p>
    {adding||current.photo_count>0?<Gallery key={current.id+'-'+adding} query={adding?{...albumQuery(null),group_similar:true}:albumQuery(current.id)}
      revision={revision+version} size={size} onCount={()=>{}} onError={onError} onAddFolder={back}
      onOpen={p=>onOpen(p,current.id)} selectionOnly={adding}
      selectionActions={(ids,clear)=>adding?<button disabled={busy} onClick={()=>void change('add',ids,()=>setAdding(false))}>Добавить в альбом</button>:<>
        {ids.length===1&&<button disabled={busy} onClick={()=>void change('cover',ids,clear)}>Сделать обложкой</button>}
        <button disabled={busy} onClick={()=>void change('exclude',ids,clear)}>Исключить из альбома</button></>}/>
    :<div className="empty-state"><Images/><h2>В альбоме пока нет фотографий</h2></div>}</>
  :<div className="event-list">{items.map(a=><AlbumCard key={a.id} album={a} open={()=>onSelect(a.id)}/>)}</div>}
  {dialog==='create'&&<AlbumPicker ids={[]} onClose={()=>setDialog(null)} onSaved={newId=>{setDialog(null);onSelect(newId);setVersion(n=>n+1);}}/>}
  {current&&(dialog==='rename'||dialog==='delete')&&<Dialog title={dialog==='delete'?'Удалить альбом?':'Переименовать альбом'} onClose={()=>{if(!busy)setDialog(null);}}>
    <form onSubmit={e=>{e.preventDefault();void change(dialog);}}><div className="event-dialog">{dialog==='rename'?<label>Название<input autoFocus required maxLength={120} value={name} onChange={e=>setName(e.target.value)}/></label>:<p>Удалить альбом «{current.name}»? Фотографии сохранятся в медиатеке и других подборках.</p>}{error&&<p role="alert">{error}</p>}</div>
    <div className="dialog-actions"><button type="button" disabled={busy} onClick={()=>setDialog(null)}>Отмена</button><button disabled={busy||(dialog==='rename'&&!name.trim())}>{dialog==='delete'?'Удалить альбом':'Сохранить'}</button></div></form>
  </Dialog>}
  </section>;
}
