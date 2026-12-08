import {useEffect,useId,useState} from 'react';
import Dialog from './Dialog';
import {api,assetUrl,fileName,readableError} from './api';
import type {Photo} from './api';
import './portraits.css';

function VersionField({label,photos,value,other,onChange,disabled}:{
  label:string;photos:Photo[];value:number;other:number;onChange:(id:number)=>void;disabled:boolean;
}){
  const fieldId=useId();
  const photo=photos.find(item=>item.id===value);
  const [preview,setPreview]=useState<{id:number;src:string}|null>(null);
  useEffect(()=>{
    if(!photo)return;
    let active=true;
    api.preview(photo.id,512).then(result=>{
      if(active)setPreview({id:photo.id,src:assetUrl(result.path)});
    }).catch(()=>{if(active)setPreview({id:photo.id,src:''});});
    return ()=>{active=false;};
  },[photo]);
  return <div className="portrait-field">
    <label htmlFor={fieldId}>{label}</label>
    <select id={fieldId} value={value||''} onChange={event=>onChange(Number(event.target.value))} disabled={disabled} required>
      <option value="">Выберите файл</option>
      {photos.map(item=><option key={item.id} value={item.id} title={item.path} disabled={item.id===other}>
        {fileName(item.path)} · {item.path.split(/[\\/]/).at(-2)}
      </option>)}
    </select>
    {photo&&<div className="portrait-link-preview">
      {preview?.id!==photo.id?<span role="status">Загрузка…</span>:preview.src?
        <img src={preview.src} alt={fileName(photo.path)}/>:<span>Предпросмотр недоступен</span>}
    </div>}
    {photo&&<span className="file-path">{photo.path.replace(/^\\\\\?\\/,'')}</span>}
  </div>;
}

export default function LinkPortraitDialog({stackId,photos,onClose,onLinked}:{
  stackId:number;photos:Photo[];onClose:()=>void;onLinked:()=>void;
}){
  const [blurred,setBlurred]=useState(0);
  const [sharp,setSharp]=useState(0);
  const [busy,setBusy]=useState(false);
  const [error,setError]=useState('');
  async function submit(){
    const first=photos.find(photo=>photo.id===blurred);
    const second=photos.find(photo=>photo.id===sharp);
    if(!first||!second||first.id===second.id||busy)return;
    setBusy(true);
    setError('');
    try{
      await api.portraitChange({action:'link',stack_id:stackId,blurred:first,sharp:second});
      onLinked();
    }catch(error){
      setError(readableError(error));
      setBusy(false);
    }
  }
  return <Dialog title="Связать версии портрета" className="portrait-link-dialog" onClose={()=>{if(!busy)onClose();}}>
    <form onSubmit={event=>{event.preventDefault();void submit();}} aria-busy={busy}>
      <div className="portrait-link-body">
        <p>Выберите две версии одного снимка. Оба файла останутся на диске.</p>
        <div className="portrait-fields">
          <VersionField label="С размытием" photos={photos} value={blurred} other={sharp} onChange={setBlurred} disabled={busy}/>
          <VersionField label="Без размытия" photos={photos} value={sharp} other={blurred} onChange={setSharp} disabled={busy}/>
        </div>
        {error&&<p role="alert">{error}</p>}
      </div>
      <div className="dialog-actions">
        <button type="button" onClick={onClose} disabled={busy}>Отмена</button>
        <button type="submit" className="primary" disabled={!blurred||!sharp||busy}>Связать</button>
      </div>
    </form>
  </Dialog>;
}
