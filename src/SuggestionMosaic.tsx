import {useEffect,useMemo,useRef,useState} from 'react';
import {ChevronLeft,ChevronRight} from 'lucide-react';
import {api,fileName,readableError} from './api';
import type {Face,PeopleBatch,Person,ProfileSuggestion} from './api';
import Dialog from './Dialog';
import FaceImage from './FaceImage';
import {FramedPhoto,type ReviewGroup} from './PeopleReview';
import {PersonPicker} from './PersonPicker';

const PAGE_SIZE=24;
const format=new Intl.NumberFormat('ru-RU');
type Profile=Pick<Person,'id'|'name'>;

export default function SuggestionMosaic({person,revision,onSaved,onRefresh,onManualReview}:{
  person:Profile;revision:string;onSaved:(batch:PeopleBatch|null,target:Profile,rejections:number)=>void;onRefresh:()=>void;
  onManualReview?:(group:ReviewGroup)=>void;
}){
  const [results,setResults]=useState<{revision:string;data:ProfileSuggestion}|null>(null);
  const [loadError,setLoadError]=useState('');
  const [edits,setEdits]=useState(new Map<number,number|null>());
  const [rejections,setRejections]=useState(new Set<number>());
  const [profile,setProfile]=useState<Profile|null>(null);
  const [profileDraft,setProfileDraft]=useState<Profile|null>(null);
  const [preview,setPreview]=useState<Face|null>(null);
  const [offset,setOffset]=useState(0);
  const [busy,setBusy]=useState(false);
  const [saveError,setSaveError]=useState('');
  const saving=useRef(false);
  const titleRef=useRef<HTMLHeadingElement>(null);
  const target=profile??person;
  const alternate=target.id!==person.id;
  const data=results?.revision===revision?results.data:null;
  const [eligibility,setEligibility]=useState<{data:ProfileSuggestion;profile:number;ids:Set<number>}|null>(null);
  const [eligibilityError,setEligibilityError]=useState('');
  const allowed=alternate&&eligibility?.data===data&&eligibility.profile===target.id?eligibility.ids:null;
  const checking=alternate&&!allowed;

  useEffect(()=>{
    let active=true;
    setLoadError('');
    api.profileSuggestion(person.id).then(value=>{
      if(active)setResults({revision,data:value});
    }).catch(error=>{if(active)setLoadError(readableError(error));});
    return()=>{active=false;};
  },[person.id,revision]);

  useEffect(()=>{
    if(!alternate||!data?.items.length)return;
    let active=true;
    setEligibilityError('');
    api.assignableFaces(target.id,data.items.map(face=>face.id)).then(ids=>{
      if(active)setEligibility({data,profile:target.id,ids:new Set(ids)});
    }).catch(error=>{if(active)setEligibilityError(readableError(error));});
    return()=>{active=false;};
  },[alternate,data,target.id]);

  const defaults=useMemo(()=>new Set(data?.preselected_face_ids),[data]);
  const photos=useMemo(()=>{
    const groups=new Map<number,Face[]>();
    for(const face of data?.items??[]){
      const group=groups.get(face.photo_id);
      if(group)group.push(face);
      else groups.set(face.photo_id,[face]);
    }
    return [...groups.values()];
  },[data]);
  const selectablePhotos=useMemo(()=>photos
    .map(group=>allowed?group.filter(face=>allowed.has(face.id)):group)
    .filter(group=>group.length>0),[photos,allowed]);
  const hasConflicts=photos.some(group=>group.length>1);
  const selected=useMemo(()=>{
    const result=new Map<number,number>();
    for(const group of selectablePhotos){
      for(const face of group){
        const checked=(!alternate&&rejections.has(face.id))?false:
          edits.has(face.photo_id)?edits.get(face.photo_id)===face.id:!alternate&&defaults.has(face.id);
        if(checked)result.set(face.photo_id,face.id);
      }
    }
    return result;
  },[selectablePhotos,edits,defaults,alternate,rejections]);

  function resetDraft(){
    setEdits(new Map());
    setRejections(new Set());
    setProfile(null);
    setSaveError('');
  }

  async function save(){
    if(saving.current||(checking&&!!selected.size)||(!selected.size&&!rejections.size))return;
    saving.current=true;
    setBusy(true);
    setSaveError('');
    try{
      const id=await api.peopleChange({
        action:'apply_profile_suggestion',profile_id:person.id,person_id:selected.size?target.id:person.id,
        face_ids:[...selected.values()],rejected_face_ids:[...rejections],
      });
      if(id===null&&selected.size)throw new Error('Photo Roll не вернул номер назначения.');
      resetDraft();
      onSaved(id===null?null:{id,photo_count:selected.size},target,rejections.size);
    }catch(error){setSaveError(readableError(error));}
    finally{saving.current=false;setBusy(false);}
  }

  if(loadError)return <div className="empty-state" role="alert">
    <h2>Не удалось открыть предложения</h2><p>{loadError}</p><button type="button" onClick={onRefresh}>Повторить</button>
  </div>;
  if(!data)return <div className="empty-state" role="status">Ищем похожие лица…</div>;
  if(!data.items.length&&!rejections.size)return <div className="empty-state">
    <h2>Предложений пока нет</h2>
    <p>Откройте поштучную проверку, чтобы посмотреть другие совпадения.</p>
  </div>;

  const page=Math.min(offset,Math.max(0,Math.floor((photos.length-1)/PAGE_SIZE)*PAGE_SIZE));
  function goToPage(value:number){
    setOffset(value);
    titleRef.current?.focus();
  }

  return <article className="suggestion-mosaic" aria-labelledby="suggestion-title" data-profile-id={person.id}>
    <header className="suggestion-header">
      <div>
        <h2 id="suggestion-title" ref={titleRef} tabIndex={-1}>Возможно, это {person.name}</h2>
        <p>Откройте портрет, чтобы проверить рамку на снимке. Отметьте лица для добавления в профиль.</p>
      </div>
      <div className="suggestion-profile">
        <span>Профиль для назначения <strong>{target.name}</strong></span>
        <button type="button" disabled={busy} onClick={()=>setProfileDraft(target)}>Сменить профиль</button>
        {onManualReview&&data.items.length>0&&<button type="button" disabled={busy} onClick={()=>onManualReview({
          candidate:person,mixed:hasConflicts,photo_ids:photos.map(([face])=>face.photo_id),
          members:data.items.map(face=>({face_id:face.id,photo_id:face.photo_id,path:face.path,candidate_id:person.id})),
        })}>Назначить вручную</button>}
      </div>
    </header>
    <fieldset className="suggestion-fields" disabled={busy} aria-label="Лица для назначения">
      <div className="review-confirm suggestion-confirm">
        <span role="status">{checking?'':`Выбрано фото: ${format.format(selected.size)} из ${format.format(selectablePhotos.length)}`}</span>
        <button type="button" className="primary" disabled={checking&&!!selected.size||!selected.size&&!rejections.size}
          onClick={()=>void save()}>{busy?'Сохраняем…':!selected.size&&rejections.size
            ?`Сохранить исключения · ${format.format(rejections.size)}`
            :`Добавить в профиль «${target.name}» · ${format.format(checking?0:selected.size)} фото`}</button>
      </div>
      {rejections.size>0&&<p role="status" className="people-hint">
        Исключения для профиля «{person.name}» ({format.format(rejections.size)}) сохранятся во вкладке «Отказы» после применения.
      </p>}
      {saveError&&<p role="alert" className="people-error">{saveError}</p>}
      <div className="suggestion-tools">
        <div className="people-actions" aria-label="Выбор для всей подборки">
          <button type="button" disabled={checking||!selectablePhotos.some(group=>group.length===1)} onClick={()=>{
            const choices=new Map(selected);
            for(const [face,...others] of selectablePhotos){
              if(!others.length)choices.set(face.photo_id,face.id);
            }
            if(!alternate){
              const checked=new Set(choices.values());
              setRejections(previous=>new Set([...previous].filter(id=>!checked.has(id))));
            }
            setEdits(choices);setSaveError('');
          }}>{hasConflicts?'Выбрать снимки с одной рамкой':'Выбрать все'}</button>
          <button type="button" disabled={checking||selected.size===0} onClick={()=>{
            if(!alternate)setRejections(previous=>new Set([...previous,...[...selected.values()].filter(id=>defaults.has(id))]));
            setEdits(previous=>new Map([...previous,...[...selected.keys()].map(id=>[id,null] as const)]));
            setSaveError('');
          }}>Снять все</button>
          {(edits.size>0||rejections.size>0||alternate)&&<button type="button" onClick={resetDraft}>Отменить изменения</button>}
        </div>
        {photos.length>PAGE_SIZE&&<div className="suggestion-pages" aria-label="Страницы снимков">
          <button type="button" aria-label="Предыдущая страница" disabled={!page}
            onClick={()=>goToPage(page-PAGE_SIZE)}><ChevronLeft size={18}/></button>
          <span role="status">{page+1}–{Math.min(page+PAGE_SIZE,photos.length)} из {format.format(photos.length)} фото</span>
          <button type="button" aria-label="Следующая страница" disabled={page+PAGE_SIZE>=photos.length}
            onClick={()=>goToPage(page+PAGE_SIZE)}><ChevronRight size={18}/></button>
        </div>}
      </div>
      {checking&&!eligibilityError&&<p role="status">Проверяем доступные лица для {target.name}…</p>}
      {checking&&eligibilityError&&<p role="alert" className="people-error">{eligibilityError}</p>}
      <div className="suggestion-tiles">
        {photos.slice(page,page+PAGE_SIZE).flatMap(group=>group.map((face,index)=>{
          const label=`лицо ${index+1} на снимке ${fileName(face.path)}`;
          const checked=!checking&&selected.get(face.photo_id)===face.id;
          const unavailable=allowed!==null&&!allowed.has(face.id);
          return <div key={face.id} className="suggestion-tile" data-face-id={face.id} data-selected={checked}>
            <button type="button" className="suggestion-portrait" aria-label={`Открыть снимок · ${label}`}
              onClick={()=>setPreview(face)}><FaceImage faceId={face.id}/></button>
            <label className="suggestion-mark">
              <input type="checkbox" checked={checked} disabled={checking||unavailable}
                aria-label={`Включить ${label}${unavailable?' (недоступно для этого профиля)':''}`}
                onChange={event=>{
                  const value=event.currentTarget.checked?face.id:null;
                  if(!alternate&&(value!==null||defaults.has(face.id))){
                    setRejections(previous=>{
                      const next=new Set(previous);
                      if(value===null)next.add(face.id);
                      else next.delete(face.id);
                      return next;
                    });
                  }
                  setEdits(previous=>new Map(previous).set(face.photo_id,value));
                  setSaveError('');
                }}/>
            </label>
            <span className="suggestion-file" title={fileName(face.path)}>
              {fileName(face.path)}{group.length>1&&` · лицо ${index+1}`}
            </span>
            {unavailable&&<small>Недоступно</small>}
          </div>;
        }))}
      </div>
      {hasConflicts&&<p className="people-hint">На снимках с несколькими рамками выберите нужное лицо вручную.</p>}
    </fieldset>
    {preview&&<Dialog title="Исходный снимок" className="face-editor people-review" onClose={()=>setPreview(null)}>
      <figure className="face-editor-body review-figure">
        <FramedPhoto photoId={preview.photo_id} faceId={preview.id} faces={[preview]}/>
        <figcaption>{fileName(preview.path)}</figcaption>
      </figure>
    </Dialog>}
    {profileDraft&&<Dialog title="Профиль для назначения" className="people-dialog" onClose={()=>setProfileDraft(null)}>
      <div className="people-dialog-body">
        <PersonPicker value={profileDraft.id} onChange={(id,name)=>{
          if(id!==null&&name!==undefined)setProfileDraft({id,name});
        }}/>
        <button type="button" className="primary" onClick={()=>{
          setProfile(profileDraft.id===person.id?null:profileDraft);
          setEligibilityError('');
          setSaveError('');
          setProfileDraft(null);
        }}>Выбрать профиль</button>
      </div>
    </Dialog>}
  </article>;
}
