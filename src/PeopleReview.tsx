import {useEffect,useRef,useState} from 'react';
import {api,assetUrl,fileName,readableError} from './api';
import type {Face,FaceCluster,PeopleBatch,PeopleChange,PhotoMatch,Preview,ReviewMember} from './api';
import Dialog from './Dialog';
import FaceImage from './FaceImage';
import {PersonPicker} from './PersonPicker';
import './people.css';

async function photoFaces(photoId:number){
  const query={mode:'photo',photo_id:photoId,limit:100};
  const first=await api.peopleFaces(query);
  const rest=await Promise.all(Array.from({length:Math.max(0,Math.ceil(first.total/100)-1)},
    (_,i)=>api.peopleFaces({...query,offset:(i+1)*100})));
  return first.items.concat(...rest.map(page=>page.items));
}

export function FramedPhoto({photoId,faceId,faces,onSelect}:{photoId:number;faceId:number|null;faces:Face[];onSelect?:(id:number)=>void}){
  const [preview,setPreview]=useState<Preview|null>(null);
  const [error,setError]=useState('');
  useEffect(()=>{
    let active=true;
    api.preview(photoId,2048).then(value=>{if(active)setPreview(value);}).catch(e=>{if(active)setError(readableError(e));});
    return()=>{active=false;};
  },[photoId]);
  if(error)return <p role="alert" className="people-error">{error}</p>;
  if(!preview)return <p role="status">Загружаем снимок…</p>;
  return <div className="face-source review-photo">
    <img src={assetUrl(preview.path)} width={preview.details.width} height={preview.details.height}
      alt="Фотография с выделенным лицом" onError={()=>setError('Не удалось показать снимок.')}/>
    {faces.map((face,i)=>{
      const [x,y,w,h]=face.bounds;
      const style={left:`${x/face.width*100}%`,top:`${y/face.height*100}%`,
        width:`${w/face.width*100}%`,height:`${h/face.height*100}%`};
      const className=`face-box ${face.id===faceId?'selected':''}`;
      return onSelect?<button key={face.id} type="button" className={className} style={style}
        aria-label={`Выбрать лицо ${i+1}${face.person_name?`: ${face.person_name}`:''}`}
        aria-pressed={face.id===faceId} onClick={()=>onSelect(face.id)}><span>{i+1}</span></button>
        :face.id===faceId&&<span key={face.id} className={className} style={style} aria-hidden="true"/>;
    })}
  </div>;
}

function GroupPhoto({member}:{member:ReviewMember}){
  const [faces,setFaces]=useState<Face[]>([]);
  const [error,setError]=useState('');
  useEffect(()=>{
    let active=true;
    photoFaces(member.photo_id).then(items=>{if(active)setFaces(items);}).catch(e=>{if(active)setError(readableError(e));});
    return()=>{active=false;};
  },[member.photo_id]);
  return <>
    <FramedPhoto photoId={member.photo_id} faceId={member.face_id} faces={faces}/>
    {error&&<p role="alert" className="people-error">{error}</p>}
    {faces.length>0&&!faces.some(face=>face.id===member.face_id)&&<p role="alert">Лицо больше недоступно. Откройте подборку заново.</p>}
  </>;
}

const REVIEW_PAGE=24;

function ReviewSelection({members,selected,onChange,candidateId}:{
  members:ReviewMember[];selected:Map<number,number>;onChange:(value:Map<number,number>)=>void;candidateId?:number|null;
}){
  const [active,setActive]=useState(members[0]);
  const [offset,setOffset]=useState(0);
  function toggle(member:ReviewMember){
    const next=new Map(selected);
    if(next.get(member.photo_id)===member.face_id)next.delete(member.photo_id);
    else next.set(member.photo_id,member.face_id);
    onChange(next);
    setActive(member);
  }
  function page(value:number){
    setOffset(value);
    setActive(members[value]);
  }
  return <div className="review-selection">
    <figure className="review-figure">
      <GroupPhoto key={active.photo_id} member={active}/>
      <figcaption>{fileName(active.path)}</figcaption>
    </figure>
    <div className="review-members" aria-label="Лица для назначения">
      {members.slice(offset,offset+REVIEW_PAGE).map((member,i)=>{
        const label=`лицо ${offset+i+1} на снимке ${fileName(member.path)}`;
        const matches=candidateId!=null&&member.candidate_id===candidateId;
        return <div key={member.face_id} className="review-member" data-face-id={member.face_id}>
          <button type="button" aria-label={`Показать ${label}${matches?' Совпадение с подсказкой':''}`} aria-pressed={member.face_id===active.face_id}
            onClick={()=>setActive(member)}>
            <span className="face-strip-thumb"><FaceImage faceId={member.face_id}/></span>
            <span>{fileName(member.path)}{matches&&<> <small>Совпадение с подсказкой</small></>}</span>
          </button>
          <label><input type="checkbox" checked={selected.get(member.photo_id)===member.face_id}
            aria-label={`Включить ${label}`} onChange={()=>toggle(member)}/>Включить</label>
        </div>;
      })}
    </div>
    {members.length>REVIEW_PAGE&&<div className="people-actions" aria-label="Страницы лиц">
      <button type="button" disabled={!offset} onClick={()=>page(offset-REVIEW_PAGE)}>Назад</button>
      <span>{offset+1}–{Math.min(offset+REVIEW_PAGE,members.length)} из {members.length}</span>
      <button type="button" disabled={offset+REVIEW_PAGE>=members.length} onClick={()=>page(offset+REVIEW_PAGE)}>Дальше</button>
    </div>}
  </div>;
}

export function UndoPeopleBatch({batch,onUndo,onChanged}:{batch:PeopleBatch;onUndo:()=>void;onChanged:()=>void}){
  const [busy,setBusy]=useState(false);
  const [error,setError]=useState('');
  async function undo(){
    setBusy(true);
    setError('');
    try{
      await api.peopleChange({action:'undo_batch',batch_id:batch.id});
      onUndo();
      onChanged();
    }catch(e){setError(readableError(e));}
    finally{setBusy(false);}
  }
  return <div className="review-undo">
    <div className="people-actions">
      <span>Последнее назначение · {batch.photo_count} фото</span>
      <button type="button" disabled={busy} onClick={()=>void undo()}>Отменить назначение</button>
    </div>
    {error&&<p className="people-error" role="alert">{error}</p>}
  </div>;
}

export type ReviewGroup=Pick<FaceCluster,'candidate'|'mixed'|'members'|'photo_ids'>;

export function GroupReview({cluster,onClose,onSaved}:{cluster:ReviewGroup;onClose:()=>void;onSaved:(batch:PeopleBatch)=>void}){
  const [selected,setSelected]=useState(new Map<number,number>());
  const [target,setTarget]=useState(cluster.candidate?.id??null);
  const [targetName,setTargetName]=useState(cluster.candidate?.name??'');
  const [name,setName]=useState('');
  const [mode,setMode]=useState<'suggested'|'existing'|'new'>(cluster.candidate?'suggested':'existing');
  const [busy,setBusy]=useState(false);
  const saving=useRef(false);
  const [error,setError]=useState('');
  async function save(){
    if(saving.current||!selected.size)return;
    saving.current=true;
    setBusy(true);
    setError('');
    try{
      const id=await api.peopleChange({action:'batch_assign',face_ids:[...selected.values()],
        person_id:mode==='new'?null:target,name:mode==='new'?name.trim():null});
      if(id!==null)onSaved({id,photo_count:selected.size});
    }catch(e){setError(readableError(e));}
    finally{saving.current=false;setBusy(false);}
  }
  return <Dialog title="Проверка группы лиц" onClose={()=>{if(!saving.current)onClose();}} className="face-editor people-review">
    <fieldset disabled={busy} className="face-editor-body people-review-fields">
      {cluster.mixed?<p className="review-note">В группе могут быть разные люди. Выберите лица одного человека, по одному на снимок.</p>
        :<p className="review-note">Откройте снимки и включите лица одного человека.</p>}
      <ReviewSelection members={cluster.members} selected={selected} onChange={setSelected} candidateId={cluster.candidate?.id}/>
      <div className="people-actions" aria-label="Способ выбора человека">
        {cluster.candidate&&<button type="button" aria-pressed={mode==='suggested'} onClick={()=>{
          setMode('suggested');setTarget(cluster.candidate!.id);setTargetName(cluster.candidate!.name);
        }}>{cluster.candidate.name} · подсказка</button>}
        <button type="button" aria-pressed={mode==='existing'} onClick={()=>setMode('existing')}>Выбрать человека</button>
        <button type="button" aria-pressed={mode==='new'} onClick={()=>setMode('new')}>Новый человек</button>
      </div>
      {mode==='existing'&&<PersonPicker value={target} onChange={(id,n)=>{setTarget(id);setTargetName(n??'');}}/>}
      {mode==='new'&&<label className="review-name">Имя нового человека<input name="group-person-name" value={name}
        maxLength={120} onChange={event=>setName(event.target.value)}/></label>}
      {error&&<p className="people-error" role="alert">{error}</p>}
      <div className="review-confirm">
        <span role="status">Выбрано снимков: {selected.size} из {cluster.photo_ids.length}</span>
        <button type="button" className="primary" disabled={!selected.size||(mode==='new'?!name.trim():!target)}
          onClick={()=>void save()}>{busy?'Сохраняем…':`Назначить${(mode==='new'?name.trim():targetName)?` · ${mode==='new'?name.trim():targetName}`:''}`}</button>
      </div>
    </fieldset>
  </Dialog>;
}

export function PhotoPeopleReview({photoId,onClose,onChanged}:{photoId:number;onClose:()=>void;onChanged:()=>void}){
  const [faces,setFaces]=useState<Face[]|null>(null);
  const [faceId,setFaceId]=useState<number|null>(null);
  const [match,setMatch]=useState<PhotoMatch|null>(null);
  const [matching,setMatching]=useState(false);
  const [mode,setMode]=useState<'choice'|'manual'|'extras'>('choice');
  const [target,setTarget]=useState<number|null>(null);
  const [name,setName]=useState('');
  const [extras,setExtras]=useState(new Map<number,number>());
  const [error,setError]=useState('');
  const [matchError,setMatchError]=useState('');
  const [status,setStatus]=useState('');
  const [busy,setBusy]=useState(false);
  const saving=useRef(false);
  const [batch,setBatch]=useState<PeopleBatch|null>(null);
  const [revision,setRevision]=useState(0);
  const face=faces?.find(f=>f.id===faceId)??null;
  const usable=faces?.filter(f=>!f.not_face)??[];

  useEffect(()=>{
    let active=true;
    photoFaces(photoId).then(items=>{
      if(!active)return;
      setFaces(items);
      setFaceId(id=>items.some(f=>!f.not_face&&f.id===id)?id:items.find(f=>!f.not_face)?.id??null);
    }).catch(e=>{if(active)setError(readableError(e));});
    return()=>{active=false;};
  },[photoId,revision]);

  const needsMatch=face!==null&&face.person_id===null&&mode==='choice';
  useEffect(()=>{
    if(!needsMatch)return;
    let active=true;
    setMatching(true);
    setMatchError('');
    api.photoMatch(faceId!).then(value=>{if(active)setMatch(value);}).catch(e=>{
      if(active)setMatchError(readableError(e));
    }).finally(()=>{if(active)setMatching(false);});
    return()=>{active=false;};
  },[faceId,needsMatch,revision]);

  function select(id:number){
    if(id===faceId||saving.current)return;
    setFaceId(id);
    setMatch(null);
    setMode('choice');
    setTarget(null);
    setName('');
    setExtras(new Map());
    setStatus('');
    setError('');
    setMatchError('');
  }

  async function run(change:PeopleChange,after:(id:number|null)=>void){
    if(saving.current)return;
    saving.current=true;
    setBusy(true);
    setError('');
    setStatus('');
    try{
      const id=await api.peopleChange(change);
      after(id);
      setRevision(value=>value+1);
      onChanged();
    }catch(e){setError(readableError(e));}
    finally{saving.current=false;setBusy(false);}
  }

  function assign(personId:number|null,newName:string|null,additional:number[]){
    if(!face)return;
    const faceIds=[face.id,...additional];
    void run({action:'batch_assign',face_ids:faceIds,person_id:personId,name:newName,direct_face_id:face.id},id=>{
      if(id!==null)setBatch({id,photo_count:faceIds.length});
      setMatch(null);
      setMode('choice');
      setExtras(new Map());
    });
  }

  function chooseName(personId:number|null,newName:string|null){
    if(!face)return;
    void run({action:'name_face',face_id:face.id,person_id:personId,name:newName},()=>{
      setMatch(null);
      setMode('choice');
      setTarget(null);
      setName('');
      setStatus('Имя сохранено.');
    });
  }

  const candidate=match?.candidate;
  return <Dialog title="Лица на фотографии" onClose={()=>{if(!saving.current)onClose();}} className="face-editor people-review">
    <fieldset disabled={busy} className="face-editor-body people-review-fields">
      {error&&<p role="alert" className="people-error">{error}</p>}
      {!faces&&!error&&<p role="status">Загружаем найденные лица…</p>}
      {faces&&!usable.length&&<p>На снимке нет найденных лиц. Результаты появятся после анализа лиц.</p>}
      {face&&<>
        <FramedPhoto photoId={photoId} faceId={face.id} faces={usable} onSelect={select}/>
        <div className="face-multistrip" aria-label="Лица на снимке">
          {usable.map((item,i)=><button type="button" key={item.id} className="face-strip-card"
            aria-pressed={item.id===face.id} onClick={()=>select(item.id)}>
            <span className="face-strip-thumb"><FaceImage faceId={item.id}/></span>
            <span>Лицо {i+1}<small>{item.person_name??'Без имени'}</small></span>
          </button>)}
        </div>
        {face.person_id!==null?<div className="people-actions">
          <strong>{face.person_name}</strong>
          {!face.reference&&<button type="button" onClick={()=>void run({action:'confirm_assigned',face_id:face.id,
            person_id:face.person_id!},()=>{setBatch(null);setStatus('Лицо подтверждено лично.');})}>Подтвердить лицо лично</button>}
        </div>:mode==='manual'?<>
          <PersonPicker value={target} onChange={setTarget}/>
          <div className="people-actions">
            <button type="button" className="primary" disabled={!target} onClick={()=>chooseName(target,null)}>Назначить имя</button>
            <button type="button" onClick={onClose}>Оставить без имени</button>
          </div>
          <form className="people-create" onSubmit={event=>{event.preventDefault();if(name.trim())chooseName(null,name.trim());}}>
            <label>Новый человек<input name="photo-person-name" value={name} onChange={event=>setName(event.target.value)} maxLength={120}/></label>
            <button type="submit" disabled={!name.trim()}>Создать и назначить</button>
          </form>
        </>:mode==='extras'&&candidate&&match?<div className="review-selection">
          <p>Проверьте похожие лица для {candidate.name}.</p>
          <ReviewSelection members={match.extras} selected={extras} onChange={setExtras}/>
          <div className="people-actions"><button type="button" onClick={()=>setMode('choice')}>К выбранному лицу</button></div>
        </div>:<>
          {matchError&&<p role="alert" className="people-error">{matchError}</p>}
          {matching?<p role="status">Ищем совпадение…</p>:candidate&&<div className="review-question">
            <strong>Это {candidate.name}?</strong>
            <p>Дополнительных снимков к назначению: {extras.size}{match!.extras.length>0?` из ${match!.extras.length}`:''}</p>
            <div className="people-actions">
              <button type="button" className="primary" onClick={()=>assign(candidate.id,null,[...extras.values()])}>Да</button>
              <button type="button" onClick={()=>void run({action:'reject_hint',face_id:face.id,person_id:candidate.id},()=>{
                setMatch(null);setExtras(new Map());setMode('manual');setStatus('Подсказка отклонена.');
              })}>Нет</button>
              {match!.extras.length>0&&<button type="button" onClick={()=>setMode('extras')}>Проверить похожие</button>}
            </div>
          </div>}
          <div className="people-actions">
            <button type="button" onClick={()=>setMode('manual')}>Выбрать имя вручную</button>
            <button type="button" onClick={onClose}>Оставить без имени</button>
          </div>
        </>}
      </>}
      {status&&<p role="status">{status}</p>}
      {batch&&<UndoPeopleBatch key={batch.id} batch={batch} onChanged={onChanged} onUndo={()=>{
        setBatch(null);setStatus('Назначение отменено.');setRevision(value=>value+1);
      }}/>}
      {busy&&<p role="status">Сохраняем…</p>}
    </fieldset>
  </Dialog>;
}
