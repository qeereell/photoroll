import {useEffect,useRef,useState} from 'react';
import {ArrowLeft,Check,ImageOff,Plus,UserCheck,Users} from 'lucide-react';
import {api,assetUrl,fileName,readableError} from './api';
import type {ClusterOverview as Overview,Face,NamedMatch,Page,Person,PeopleBatch,PeopleChange,PeopleSummary,Photo,Preview,Suggestions,SuggestionRefresh} from './api';
import FaceImage from './FaceImage';
import {PinButton,type PinModel} from './Pins';
import Dialog from './Dialog';
import Gallery from './Gallery';
import Viewer from './Viewer';
import {ChoiceLabel,navigateChoices} from './NavigationChoice';
import {PAGE,Paging,PersonPicker} from './PersonPicker';
import {GroupReview,UndoPeopleBatch,type ReviewGroup} from './PeopleReview';
import SuggestionMosaic from './SuggestionMosaic';
import ClusterOverview from './ClusterOverview';
import './people.css';

const nf=new Intl.NumberFormat('ru-RU');

function OtherPerson({face,source,onClose,onSaved}:{face:Face;source:Person;onClose:()=>void;onSaved:()=>void}){
  const [target,setTarget]=useState<number|null>(null);const [name,setName]=useState('');const [busy,setBusy]=useState(false);const [error,setError]=useState('');
  async function save(target:number|null,name:string|null){if(busy)return;setBusy(true);setError('');try{await api.peopleChange({action:'correct',face_id:face.id,source:source.id,target,name});onSaved();onClose();}catch(e){setError(readableError(e));}finally{setBusy(false);}}
  return <Dialog title="Другой человек" onClose={()=>{if(!busy)onClose();}} className="people-dialog"><div className="people-dialog-body">
    <div className="correction-preview"><span className="person-avatar"><FaceImage faceId={face.id}/></span><p>Кто здесь изображён?<br/><span className="muted">После сохранения оно не будет предлагаться для «{source.name}».</span></p></div>
    <fieldset disabled={busy} className="correction-fields"><PersonPicker value={target} onChange={setTarget} exclude={source.id}/><button type="button" className="primary" disabled={!target} onClick={()=>void save(target,null)}>Назначить выбранному</button>
    <form onSubmit={e=>{e.preventDefault();void save(null,name);}}><label>Новый человек<input name="correction-name" maxLength={120} value={name} onChange={e=>setName(e.target.value)} placeholder="Введите имя"/></label><button type="submit" disabled={!name.trim()}>Создать и назначить</button></form>
    <button type="button" onClick={()=>void save(null,null)}>Отклонить и оставить без имени</button></fieldset>
    <button type="button" disabled={busy} onClick={onClose}>Отмена</button>{error&&<p className="people-error" role="alert">{error}</p>}{busy&&<p role="status">Сохраняем…</p>}
  </div></Dialog>;
}

function cropFor(face:Face){
  const [x,y,w,h]=face.bounds;
  const side=Math.max(1,Math.min(Math.max(w,h)*1.25,face.width,face.height));
  return [
    Math.max(0,Math.min(x+w/2-side/2,face.width-side))/face.width,
    Math.max(0,Math.min(y+h/2-side/2,face.height-side))/face.height,
    side/face.width,
    side/face.height
  ];
}

function FaceEditor({initial,person,onClose,onSaved,onOpen}:{initial:Face;person:Person|null;onClose:()=>void;onSaved:()=>void;onOpen:(id:number)=>Promise<void>}){
  const [face,setFace]=useState(initial);
  const [faces,setFaces]=useState<Face[]>([]);
  const [preview,setPreview]=useState<Preview|null>(null);
  const [crop,setCrop]=useState(cropFor(initial));
  const [target,setTarget]=useState<number|null>(initial.person_id||person?.id||null);
  const [targetName,setTargetName]=useState<string>(initial.person_name||person?.name||'');
  const [name,setName]=useState('');
  const [busy,setBusy]=useState(false);
  const [error,setError]=useState('');
  const [success,setSuccess]=useState('');
  const [portraitMode,setPortraitMode]=useState(false);
  const [previousName,setPreviousName]=useState(person?.name||'');

  useEffect(()=>{
    if(!initial.person_id)return;
    let active=true;
    api.person(initial.person_id).then(p=>{if(active)setPreviousName(p.name);}).catch(()=>{});
    return()=>{active=false;};
  },[initial.person_id]);

  useEffect(()=>{
    let active=true;
    api.peopleFaces({mode:'photo',photo_id:initial.photo_id,limit:100}).then(p=>{
      if(!active)return;
      setFaces(p.items);
      const match=p.items.find(x=>x.id===initial.id);
      if(match){
        setFace(match);
        setTarget(match.person_id);
        setTargetName(match.person_name||'');
      }
    }).catch(e=>{if(active)setError(readableError(e));});
    api.preview(initial.photo_id,2048).then(p=>{if(active)setPreview(p);}).catch(e=>{if(active)setError(readableError(e));});
    return()=>{active=false;};
  },[initial.photo_id,initial.id]);

  function select(f:Face){
    setFace(f);
    setCrop(cropFor(f));
    setTarget(f.person_id);
    setTargetName(f.person_name||'');
    setPortraitMode(false);
    setError('');
    setSuccess('');
  }

  async function run(action:()=>Promise<unknown>,closeOnSuccess=false){
    if(busy)return;
    setBusy(true);
    setError('');
    setSuccess('');
    try{
      await action();
      onSaved();
      const refreshed=await api.peopleFaces({mode:'photo',photo_id:initial.photo_id,limit:100});
      setFaces(refreshed.items);
      const updated=refreshed.items.find(x=>x.id===face.id)||face;
      setFace(updated);
      setTarget(updated.person_id);
      setTargetName(updated.person_name||'');
      setSuccess(`Сохранено: ${updated.person_name||'назначено'}`);
      if(closeOnSuccess){
        onClose();
      }
    }catch(e){
      setError(readableError(e));
    }finally{
      setBusy(false);
    }
  }

  const activeIndex=faces.findIndex(f=>f.id===face.id);
  const canPortrait=face.current&&person&&face.person_id===person.id;

  return <Dialog title={initial.current?'Лица на фотографии':'Сверка после повторного анализа'} onClose={()=>{if(!busy)onClose();}} className="face-editor"><div className="face-editor-body">
    <div className="face-editor-header-info">
      <p className="muted">{fileName(initial.path)} · {faces.length} {faces.length===1?'лицо':faces.length<5?'лица':'лиц'} на снимке</p>
      {faces.length>1&&<span className="face-editor-hint">Кликните по рамке или миниатюре лица, чтобы выбрать человека для каждого из них раздельно.</span>}
    </div>

    {!initial.current&&<><div className="people-actions"><span className="person-avatar"><FaceImage faceId={initial.id}/></span><p>{previousName?`Ранее: ${previousName}`:'Ранее сохранённое лицо и решения'}</p></div><p className="review-note">Старые решения сохранены. Сравните прежнее лицо с новым результатом на этом снимке и подтвердите связь заново. Прежние отказы и сомнения перенесутся на выбранное лицо.</p></>}

    {preview&&<div className="face-source">
      <img src={assetUrl(preview.path)} width={preview.details.width} height={preview.details.height} alt="Фотография с найденными лицами"/>
      {faces.map((f,i)=><button type="button" key={f.id} className={`face-box ${f.id===face.id?'selected':''}`} aria-label={`Выбрать лицо ${i+1}`} aria-pressed={f.id===face.id} style={{left:`${f.bounds[0]/f.width*100}%`,top:`${f.bounds[1]/f.height*100}%`,width:`${f.bounds[2]/f.width*100}%`,height:`${f.bounds[3]/f.height*100}%`}} onClick={()=>select(f)}>
        <span className="face-box-badge">{i+1}{f.person_name?`: ${f.person_name}`:''}</span>
      </button>)}
    </div>}

    <div className="face-multistrip" aria-label="Лица на этом снимке">
      {faces.map((f,i)=>{
        const isSelected=f.id===face.id;
        return <button type="button" key={f.id} className={`face-strip-card ${isSelected?'active':''}`} aria-pressed={isSelected} onClick={()=>select(f)}>
          <span className="face-strip-thumb"><FaceImage faceId={f.id}/></span>
          <div className="face-strip-info">
            <strong>Лицо #{i+1}</strong>
            <span className={f.person_name?'assigned':'unassigned'}>{f.person_name||'Не назначен'}</span>
          </div>
          {isSelected&&<span className="active-dot" title="Текущее лицо">•</span>}
        </button>;
      })}
    </div>

    {!initial.current?<button type="button" className="primary" disabled={busy||face.id===initial.id||face.person_id!==null} onClick={()=>void run(()=>api.peopleChange({action:'relink',old_face:initial.id,new_face:face.id}),true)}>Подтвердить новое лицо</button>:<>
      <div className="people-actions">
        <button type="button" disabled={busy} onClick={()=>void onOpen(face.photo_id)}>Открыть фотографию</button>
        {canPortrait&&<button type="button" onClick={()=>setPortraitMode(!portraitMode)} aria-expanded={portraitMode}>Сделать портретом</button>}
      </div>

      {portraitMode&&preview&&canPortrait?<section className="portrait-editor">
        <h3>Портрет для {person.name}</h3>
        <div className="portrait-crop">
          <img src={assetUrl(preview.path)} alt="Предпросмотр портрета" style={{width:`${100/crop[2]}%`,height:`${100/crop[3]}%`,left:`${-crop[0]/crop[2]*100}%`,top:`${-crop[1]/crop[3]*100}%`}}/>
        </div>
        <label>Масштаб<input name="crop-size" type="range" min="0.03" max="1" step="0.01" value={crop[2]*face.width/Math.min(face.width,face.height)} onChange={e=>{const side=Number(e.target.value)*Math.min(face.width,face.height);const w=side/face.width,h=side/face.height;setCrop([Math.min(crop[0],1-w),Math.min(crop[1],1-h),w,h]);}}/></label>
        <label>По горизонтали<input name="crop-x" type="range" min="0" max={Math.max(0,1-crop[2])} step="0.001" value={crop[0]} onChange={e=>setCrop([Number(e.target.value),crop[1],crop[2],crop[3]])}/></label>
        <label>По вертикали<input name="crop-y" type="range" min="0" max={Math.max(0,1-crop[3])} step="0.001" value={crop[1]} onChange={e=>setCrop([crop[0],Number(e.target.value),crop[2],crop[3]])}/></label>
        <p className="muted">Меняется только портрет в Photo Roll. Оригинал сохраняется.</p>
        <button type="button" className="primary" disabled={busy} onClick={()=>void run(()=>api.faceImage(face.id,crop,person.id))}>Сохранить портрет</button>
      </section>:<>
        <div className="face-target-banner">
          <span>Назначение для <strong>Лица #{activeIndex>=0?activeIndex+1:1}</strong>:</span>
          {face.person_name?<span className="badge-assigned"><Check size={14}/> {face.person_name}</span>:<span className="badge-unassigned">человек не назначен</span>}
        </div>

        <PersonPicker value={target} onChange={(id,name)=>{setTarget(id);setTargetName(name||'');}}/>

        <div className="people-actions">
          <button type="button" className="primary" disabled={busy||!target} onClick={()=>void run(()=>api.peopleChange({action:'decide',face_id:face.id,person_id:target!,decision:'confirmed'}))}>
            Назначить Лицу #{activeIndex>=0?activeIndex+1:1}
          </button>
          <button type="button" disabled={busy||!target} onClick={()=>void run(()=>api.peopleChange({action:'decide',face_id:face.id,person_id:target!,decision:'unsure'}))}>
            Сомневаюсь
          </button>
          <button type="button" disabled={busy||!target} onClick={()=>void run(()=>api.peopleChange({action:'decide',face_id:face.id,person_id:target!,decision:'rejected'}))}>
            Это другой человек
          </button>
        </div>

        <form className="people-create" onSubmit={e=>{e.preventDefault();if(!name.trim())return;void run(async()=>{const createdId=await api.peopleChange({action:'create',name:name.trim(),face_id:face.id});setName('');return createdId;});}}>
          <label>Новый человек<input name="new-person" maxLength={120} value={name} onChange={e=>setName(e.target.value)} placeholder="Введите имя"/></label>
          <button type="submit" disabled={busy||!name.trim()}>Создать и назначить</button>
        </form>

        <div className="people-actions secondary-actions">
          <button type="button" disabled={busy} onClick={()=>void run(()=>api.peopleChange({action:'not_face',face_id:face.id,value:!face.not_face}))}>
            {face.not_face?'Вернуть к найденным лицам':'Не лицо / ошибка детектора'}
          </button>
          {face.person_id&&<button type="button" disabled={busy} onClick={()=>void run(()=>api.peopleChange({action:'remove',face_id:face.id}))}>
            Отвязать от {face.person_name||'человека'}
          </button>}
        </div>
      </>}
    </>}

    {!initial.current&&<button type="button" disabled={busy} onClick={()=>void run(()=>api.peopleChange({action:'remove',face_id:initial.id}),true)}>Убрать старую связь</button>}

    {error&&<p className="people-error" role="alert">{error}</p>}
    {success&&<p className="people-success" role="status"><Check size={16}/> {success}</p>}
    {busy&&<p role="status">Сохраняем…</p>}

    <div className="face-editor-footer">
      <button type="button" className="primary" onClick={onClose}>Готово</button>
    </div>
  </div></Dialog>;
}

export default function People({analysisStatus,onAnalyze,onViewPhotos,onAddFolder,onError,pins,initial,onCurrentChange,suggestionRefreshes}:{pins:PinModel;initial?:Person;analysisStatus:string;onAnalyze:()=>void;onViewPhotos:()=>void;onAddFolder:()=>void;onError:(s:string)=>void;onCurrentChange:(id:number|null)=>void;suggestionRefreshes:Record<number,SuggestionRefresh>}){
  const [selected,setSelected]=useState<Person|null>(initial??null);
  const selectedId=selected?.id??null;
  const suggestionRefresh=selectedId===null?undefined:suggestionRefreshes[selectedId];
  useEffect(()=>{
    onCurrentChange(selectedId);
    return ()=>onCurrentChange(null);
  },[selectedId,onCurrentChange]);
  const [tab,setTab]=useState(initial?'feed':'people');
  const [offset,setOffset]=useState(0);
  const [revision,setRevision]=useState(0);
  const [batch,setBatch]=useState<PeopleBatch|null>(null);
  const [undoStatus,setUndoStatus]=useState('');
  useEffect(()=>{
    let active=true;
    api.latestPeopleBatch().then(value=>{if(active)setBatch(value);}).catch(error=>{if(active)onError(readableError(error));});
    return()=>{active=false;};
  },[revision,onError]);

  const [search,setSearch]=useState('');
  const [people,setPeople]=useState<Page<Person>|null>(null);
  const [facePage,setFacePage]=useState<Page<Face>|null>(null);
  const [clusters,setClusters]=useState<Overview|null>(null);
  const [overviewPerson,setOverviewPerson]=useState<NamedMatch|null>(null);
  const overviewTrigger=useRef<HTMLElement|null>(null);
  const overviewBack=useRef<HTMLButtonElement>(null);
  const overviewTab=useRef<HTMLButtonElement>(null);
  const [summary,setSummary]=useState<PeopleSummary|null>(null);
  const [correction,setCorrection]=useState<Face|null>(null);
  const [includeWeak,setIncludeWeak]=useState(false);
  const [suggestions,setSuggestions]=useState<Suggestions|null>(null);
  const [individualSuggestions,setIndividualSuggestions]=useState(false);
  const [after,setAfter]=useState(0);
  const [loading,setLoading]=useState(true);
  const [failure,setFailure]=useState('');
  const [editor,setEditor]=useState<Face|null>(null);
  const [modal,setModal]=useState<'create'|'rename'|'merge'|null>(null);
  const [activeCluster,setActiveCluster]=useState<ReviewGroup|null>(null);
  const [name,setName]=useState('');
  const [target,setTarget]=useState<number|null>(null);
  const [targetName,setTargetName]=useState('');
  const [saving,setSaving]=useState(false);
  const [modalError,setModalError]=useState('');
  const [photo,setPhoto]=useState<Photo|null>(null);
  const [count,setCount]=useState(0);
  const selectedRef=useRef(selected);
  selectedRef.current=selected;

  function refresh(){setRevision(n=>n+1);void pins.refresh();}

  useEffect(()=>{
    let active=true;
    api.peopleSummary().then(p=>{if(active)setSummary(p);}).catch(e=>{if(active)setFailure(readableError(e));});
    return()=>{active=false;};
  },[revision,analysisStatus]);

  useEffect(()=>{
    let active=true;
    setLoading(true);
    setFailure('');
    const timer=setTimeout(()=>{
      const task = tab==='people'
        ? api.people({offset,limit:PAGE,search}).then(p=>{if(active)setPeople(p);})
        : tab==='clusters'
        ? api.clusterOverview().then(c=>{if(active)setClusters(c);})
        : tab==='feed'
        ? Promise.resolve()
        : tab==='suggestions'&&selected
        ? individualSuggestions
          ? api.suggestions(selected.id,after,includeWeak).then(p=>{if(active)setSuggestions(p);})
          : Promise.resolve()
        : api.peopleFaces({mode:tab,offset,limit:PAGE,person_id:selected?.id}).then(p=>{if(active)setFacePage(p);});

      task.then(()=>{if(active)setLoading(false);}).catch(e=>{if(active){setFailure(readableError(e));setLoading(false);}});
    },search?180:0);
    return()=>{active=false;clearTimeout(timer);};
  },[tab,offset,search,selected?.id,revision,after,includeWeak,individualSuggestions,analysisStatus,suggestionRefresh?.revision]);

  useEffect(()=>{
    if(!selectedRef.current)return;
    let active=true;
    api.person(selectedRef.current.id).then(current=>{
      if(active)setSelected(previous=>previous?.id===current.id?current:previous);
    }).catch(e=>{if(active)onError(readableError(e));});
    return()=>{active=false;};
  },[revision]);

  useEffect(()=>{
    if(overviewPerson)overviewBack.current?.focus();
    else if(overviewTrigger.current){
      const trigger=overviewTrigger.current;
      overviewTrigger.current=null;
      if(trigger.isConnected)trigger.focus();
      else if(tab==='clusters')overviewTab.current?.focus();
    }
  },[overviewPerson,tab]);

  function switchTab(next:string){setOverviewPerson(null);setTab(next);setOffset(0);setAfter(0);setIncludeWeak(false);setIndividualSuggestions(false);setSearch('');setFailure('');}
  function openPerson(person:Person){setSelected(person);switchTab('feed');}
  async function openPhoto(id:number){try{const value=await api.photo(id);setEditor(null);setPhoto(value);}catch(e){onError(readableError(e));}}

  async function change(change:PeopleChange){
    setSaving(true);
    setModalError('');
    try{
      const id=await api.peopleChange(change);
      if(change.action==='rename'&&selected)setSelected({...selected,name:change.name.trim()});
      if(change.action==='merge'){setSelected(null);switchTab('people');}
      setModal(null);
      refresh();
      return id;
    }catch(e){
      setModalError(readableError(e));
    }finally{
      setSaving(false);
    }
  }

  const tabs=selected
    ?[['feed','Фотографии'],['person','Исправить лица'],['suggestions','Предложения'],['unsure','Сомнения'],['rejected','Отказы'],['review','Сверка']]
    :[['people','Все люди'],['clusters','Группы похожих'],['not_face','Не лица'],['review',`Нужна сверка${summary?` · ${summary.review}`:''}`]];

  const list=tab==='suggestions'?suggestions?.items:facePage?.items;
  const mosaicPerson=tab==='clusters'?overviewPerson:tab==='suggestions'&&!individualSuggestions?selected:null;
  const busyAnalysis=['starting','running','pausing','paused','cancelling'].includes(analysisStatus);
  async function clearRejection(face:Face,person:number){
    setSaving(true);
    try{
      await api.peopleChange({action:'clear_rejection',face_id:face.id,person_id:person});
      refresh();
    }catch(error){onError(readableError(error));}
    finally{setSaving(false);}
  }

  return <section className="people-section" aria-label="Люди">
    <div className="people-heading">
      {selected?<><button type="button" className="icon-button" aria-label="Ко всем людям" onClick={()=>{setSelected(null);switchTab('people');}}><ArrowLeft size={20}/></button><div className="person-avatar"><FaceImage faceId={selected.portrait_face} file={selected.portrait_file}/></div><div className="person-title"><h1>{selected.name}</h1><p className="muted">{nf.format(selected.photo_count)} фото{selected.review_count?` · ${selected.review_count} требуют сверки`:''}</p></div><div className="people-actions"><PinButton kind="person" id={selected.id} model={pins}/><button type="button" onClick={()=>{setName(selected.name);setModalError('');setModal('rename');}}>Изменить имя</button><button type="button" onClick={()=>{setTarget(null);setTargetName('');setModalError('');setModal('merge');}}>Объединить</button></div></>:<><div><h1>Люди</h1><p className="muted">Имена и совпадения подтверждаете вы.</p></div><button type="button" onClick={()=>{setName('');setModalError('');setModal('create');}}><Plus size={18}/>Создать человека</button></>}
    </div>

    <div className="people-tabs navigation-choices" role="group" aria-label="Подборки людей" onKeyDown={navigateChoices}>
      {tabs.map(([key,label])=><button type="button" key={key} ref={key==='clusters'?overviewTab:undefined} aria-pressed={tab===key} onClick={()=>switchTab(key)}><ChoiceLabel>{label}</ChoiceLabel></button>)}
      <button type="button" onClick={refresh}>Обновить</button>
    </div>

    {batch&&<UndoPeopleBatch key={batch.id} batch={batch} onChanged={refresh} onUndo={()=>{setBatch(null);setUndoStatus('Назначение отменено.');}}/>}
    {undoStatus&&<p role="status" className="people-hint">{undoStatus}</p>}

    {tab==='people'&&<label className="people-search">Поиск по имени<input name="people-search" value={search} onChange={e=>{setSearch(e.target.value);setOffset(0);}}/></label>}

    {tab==='feed'&&selected?<><p className="people-hint">Портрет и принадлежность лиц можно изменить во вкладке «Исправить лица».</p><Gallery query={{search:'',favorite_only:false,oldest_first:false,root_id:null,person_id:selected.id}} revision={revision} size={210} onOpen={setPhoto} onCount={setCount} onError={onError} onAddFolder={onAddFolder}/><span className="sr-only">В ленте {count} фото</span></>:<div className="people-scroll">
      {tab==='suggestions'&&selected&&<div className="suggestion-switch">
        <button type="button" onClick={()=>{
          setIndividualSuggestions(!individualSuggestions);
          setSuggestions(null);
          setAfter(0);
          setIncludeWeak(false);
          if(!individualSuggestions)setLoading(true);
        }}>{individualSuggestions?'Вернуться к мозаике':'Поштучная проверка и слабые совпадения'}</button>
      </div>}
      {tab==='suggestions'&&suggestionRefresh&&<p className="people-hint" role="status">
        Новых фото в предложении после подтверждения: {nf.format(suggestionRefresh.new_photo_count)}
      </p>}
      {mosaicPerson&&<div className="cluster-mosaic">
        {overviewPerson&&<button type="button" ref={overviewBack} className="cluster-back" onClick={()=>setOverviewPerson(null)}>
          <ArrowLeft size={18}/> К группам похожих
        </button>}
        <SuggestionMosaic key={mosaicPerson.id} person={mosaicPerson}
        revision={`${revision}:${analysisStatus}:${suggestionRefreshes[mosaicPerson.id]?.revision??0}`} onRefresh={refresh}
        onManualReview={overviewPerson?setActiveCluster:undefined} onSaved={(value,profile,rejections)=>{
          if(value)setBatch(value);
          const messages=[];
          if(value)messages.push(`Добавлено в профиль «${profile.name}» · ${nf.format(value.photo_count)} фото`);
          if(rejections)messages.push(`Сохранено исключений для профиля «${mosaicPerson.name}» · ${nf.format(rejections)}`);
          setUndoStatus(messages.join('. '));
          refresh();
        }}/></div>}
      {(!mosaicPerson||tab==='clusters')&&<div hidden={!!mosaicPerson}>
      {tab==='suggestions'&&<div className="suggestion-controls"><p className="people-hint">Профиль: {suggestions?.reference_count||0} подтверждённых лиц, отказов для сравнения: {suggestions?.negative_count||0}. Сходство — не вероятность личности. Каждое совпадение проверяете вы.</p><label><input type="checkbox" name="weak-suggestions" checked={includeWeak} onChange={e=>{setIncludeWeak(e.target.checked);setAfter(0);}}/>Показать также слабые совпадения</label>{includeWeak&&<p className="review-note">Расширенный просмотр: здесь могут быть посторонние люди и ошибки детектора.</p>}</div>}

      {loading&&!(tab==='clusters'&&clusters)?<div className="empty-state" role="status">Открываем людей…</div>:failure?<div className="empty-state" role="alert"><ImageOff size={36}/><h2>Не удалось открыть раздел</h2><p>{failure}</p><button type="button" onClick={refresh}>Повторить</button></div>:tab==='people'&&people?.items.length?<><div className="people-grid">{people.items.map(p=><button type="button" className="person-card" key={p.id} onClick={()=>openPerson(p)}><span className="person-portrait"><FaceImage faceId={p.portrait_face} file={p.portrait_file}/></span><strong>{p.name}</strong><span>{nf.format(p.photo_count)} фото</span>{p.review_count>0&&<small>Нужна сверка: {p.review_count}</small>}</button>)}</div><Paging offset={offset} total={people.total} onPage={setOffset}/></>:tab==='clusters'&&clusters&&(clusters.profiles.length||clusters.groups.length)?<ClusterOverview
        overview={clusters} onGroup={setActiveCluster} onProfile={person=>{
          overviewTrigger.current=document.activeElement instanceof HTMLElement?document.activeElement:null;
          setOverviewPerson(person);
        }}/>:tab!=='people'&&tab!=='clusters'&&list?.length?<>
        {tab==='suggestions'&&<p className="people-hint">Проверено в этой части: {suggestions?.examined}. Прошло фильтр: {suggestions?.eligible}. Подтвердите только подходящие лица.</p>}
        <div className="face-grid">{list.map(f=><div className="face-card" key={f.id}><button type="button" className="face-open" onClick={()=>setEditor(f)}><span className="sr-only">Проверить лицо {f.id}: </span><span className="person-portrait"><FaceImage faceId={f.id}/></span><span>{fileName(f.path)}</span>{f.score!==null&&<small>Сходство: {f.score.toFixed(3)}</small>}{!f.current&&<small>Требуется сверка</small>}</button>{selected&&f.current&&tab==='suggestions'&&<div className="face-decisions">{(['confirmed','unsure','rejected'] as const).map((decision,i)=><button type="button" key={decision} disabled={saving} onClick={()=>{if(decision==='rejected'){setCorrection(f);return;}setSaving(true);void api.peopleChange({action:'decide',face_id:f.id,person_id:selected.id,decision}).then(refresh).catch(e=>onError(readableError(e))).finally(()=>setSaving(false));}}>{['Это он / она','Сомневаюсь','Другой человек'][i]}</button>)}</div>}{selected&&tab==='rejected'&&<div className="face-decisions"><button type="button" disabled={saving} onClick={()=>void clearRejection(f,selected.id)}>Снять отказ</button></div>}</div>)}</div>
        {tab!=='suggestions'&&facePage&&<Paging offset={offset} total={facePage.total} onPage={setOffset}/>}</>:<div className="empty-state"><Users size={42}/><h2>{tab==='people'?'Людей пока нет':tab==='clusters'?'Группы похожих лиц не найдены':tab==='review'?'Сверка не требуется':tab==='suggestions'?'Убедительных предложений в этой части нет':tab==='not_face'?'Отмеченных ошибок детектора нет':tab==='unsure'?'Нет отложенных решений':tab==='rejected'?'Нет отклонённых совпадений':'У человека пока нет назначенных лиц'}</h2><p>{tab==='people'?(search?'Попробуйте другое имя.':'Откройте «Группы похожих» или выберите «Лица на фотографии» в просмотрщике.'):tab==='clusters'?'Когда медиатека просканирована, Photo Roll находит скопления лиц высокой схожести. Если лиц мало или все уже названы, здесь пусто.':tab==='review'?'Если снимок или геометрия изменятся, старые связи будут доступны здесь для подтверждения.':tab==='suggestions'?(suggestions?.reference_count?'Можно проверить следующую часть или включить слабые совпадения. Если встретилась игрушка, откройте лицо и отметьте ошибку детектора.':'Сначала назначьте человеку хотя бы одно актуальное лицо с сохранёнными признаками.'):tab==='not_face'?'Откройте отметку, чтобы вернуть её к найденным лицам.':summary?.photos===0?'Сначала подключите папку с фотографиями.':busyAnalysis?'Анализ ещё идёт или приостановлен. Готовые результаты появляются после обновления.':summary?.analyzed===0?'Запустите анализ лиц в разделе «Сканирование».':`Обработано снимков: ${summary?.analyzed||0}. В доступных результатах нет лиц для этой подборки.`}</p>{tab==='people'&&summary&&summary.analyzed>0&&!search&&<button type="button" onClick={onViewPhotos}>Открыть фотографии</button>}{summary?.photos===0?<button type="button" onClick={onAddFolder}>Добавить папку</button>:!selected&&tab!=='review'&&<button type="button" onClick={onAnalyze}>{busyAnalysis?'Открыть ход анализа':'Анализ лиц'}</button>}</div>}
      {tab==='suggestions'&&suggestions?.next!==null&&suggestions?.next!==undefined&&<button type="button" onClick={()=>setAfter(suggestions.next!)}>Следующая часть лиц</button>}
      </div>}
    </div>}

    {correction&&selected&&<OtherPerson face={correction} source={selected} onClose={()=>setCorrection(null)} onSaved={refresh}/>}
    {editor&&<FaceEditor initial={editor} person={selected} onClose={()=>setEditor(null)} onSaved={refresh} onOpen={openPhoto}/>}

    {activeCluster&&<GroupReview cluster={activeCluster} onClose={()=>setActiveCluster(null)} onSaved={value=>{
      setActiveCluster(null);setBatch(value);setUndoStatus('');refresh();
    }}/>}
    {modal&&<Dialog title={modal==='create'?'Создать человека':modal==='rename'?'Изменить имя':'Объединить людей'} onClose={()=>{if(!saving)setModal(null);}} className="people-dialog"><div className="people-dialog-body">
      {modal==='merge'&&selected?<><p>Все подтверждённые лица «{selected.name}» будут перенесены выбранному человеку. Ошибочные назначения можно исправить отдельно.</p><PersonPicker value={target} onChange={(id,name)=>{setTarget(id);setTargetName(name||'');}} exclude={selected.id}/><button type="button" className="primary" disabled={saving||!target} onClick={()=>void change({action:'merge',source:selected.id,target:target!})}>Объединить с {targetName||'выбранным человеком'}</button></>:<form onSubmit={e=>{e.preventDefault();void change(modal==='create'?{action:'create',name,face_id:null}:{action:'rename',person_id:selected!.id,name});}}><label>Имя<input name="person-name" autoFocus maxLength={120} value={name} onChange={e=>setName(e.target.value)}/></label><button type="submit" className="primary" disabled={saving||!name.trim()}>{modal==='create'?'Создать':'Сохранить'}</button></form>}
      {modalError&&<p role="alert" className="people-error">{modalError}</p>}
    </div></Dialog>}

    {photo&&<Viewer photo={photo} query={{search:'',favorite_only:false,oldest_first:false,root_id:null,person_id:selected?.id}} onClose={()=>setPhoto(null)} onChanged={refresh} onError={onError}/>}
  </section>;
}
