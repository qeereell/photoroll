import {lazy,Suspense,useEffect,useRef,useState} from 'react';
import {listen} from '@tauri-apps/api/event';
import {invoke} from '@tauri-apps/api/core';
import {ArrowLeft,ArrowRight,CalendarDays,Check,Copy,Crop,Folder,FolderPlus,Heart,HelpCircle,Home,Images,MapPin,Menu,Moon,Pause,Play,RefreshCw,Scan,Search,Settings,Sun,Users,Film,X} from 'lucide-react';
import logoUrl from './assets/logo.png';
import Memories, {memoryAge} from './Memories';
import type {MemoryDay} from './api';
import Gallery from './Gallery';
import Events from './Events';
import {PinRow,PinSidebar,usePins} from './Pins';
import {resetFaceImages} from './FaceImage';
import type {Person,PhotoEvent,PinItem,SuggestionRefresh} from './api';
import Albums, {AlbumPicker, albumQuery} from './Albums';
import Videos from './Videos';
import Screenshots from './Screenshots';
import Duplicates from './Duplicates';
import {videoApi} from './video-api';
import {useSmartFolders,rulesFilters,SmartSidebar,SmartToolbar,SmartDialogs} from './SmartFolders';
import GalleryFilters,{emptyFilters} from './GalleryFilters';
import type {Filters} from './GalleryFilters';
import AccentEditor from './AccentEditor';
import {ChoiceLabel,navigateChoices} from './NavigationChoice';
import {accentTokens,defaultAccent,readAccent} from './appearance';
import type {Accent} from './appearance';
import People from './People';
import Dialog from './Dialog';
import Viewer from './Viewer';
import {useFaceAnalysis} from './FaceAnalysis';
import ScanQueue from './ScanQueue';
import StorageSettings from './StorageSettings';
import UpdateSettings,{useUpdates} from './UpdateSettings';
import SupportSettings from './SupportSettings';
import {api,fileName,readableError} from './api';
import type {Photo,Progress,Root,ScanJob} from './api';
import type {PlaceQuery} from './places-api';

const Places=lazy(()=>import('./Places'));
const nf=new Intl.NumberFormat('ru-RU');
const settingsTabs = ['appearance', 'storage', 'updates', 'help'] as const;
const settingsLabels = {
  appearance: 'Оформление',
  storage: 'Хранилище',
  updates: 'Обновления',
  help: 'Помощь',
};
const steps=[
  {target:'add-folder',title:'Подключите фотографии',text:'Нажмите «Добавить папку» слева и выберите папку на компьютере. Оригиналы останутся на своих местах.'},
  {target:'progress',title:'Следите за сканированием',text:'Найденные фотографии появляются постепенно. Здесь можно приостановить обход и продолжить его позже.'},
  {target:'gallery',title:'Откройте фотографию',text:'Нажмите на миниатюру для крупного просмотра. Кнопка «Сведения» покажет доступные данные, сердечко добавит снимок в избранное.'},
  {target:'search',title:'Найдите нужный снимок',text:'Начните вводить имя файла или название папки. Выберите папку в меню слева или откройте избранное, чтобы сузить список.'},
  {target:'settings',title:'Выберите тему и возвращайтесь к помощи',text:'В настройках можно сменить светлую и тёмную тему. Раздел «Помощь» позволит повторить знакомство в любое время.'},
];

export default function App(){
  const faces=useFaceAnalysis();
  const updates=useUpdates();
  const [suggestionRefreshes,setSuggestionRefreshes]=useState<Record<number,SuggestionRefresh>>({});
  useEffect(()=>{
    let active=true;
    const subscription=listen<SuggestionRefresh>('people-suggestion-refreshed',({payload})=>{
      if(active)setSuggestionRefreshes(previous=>{
        const latest=previous[payload.person_id];
        if(latest&&latest.revision>=payload.revision)return previous;
        return {...previous,[payload.person_id]:payload};
      });
    });
    return ()=>{active=false;void subscription.then(unlisten=>unlisten()).catch(()=>{});};
  },[]);
  const [booted,setBooted]=useState(false);const [roots,setRoots]=useState<Root[]>([]);
  const [view,setView]=useState<'home'|'all'|'favorites'|'people'|'scan'|'videos'|'screenshots'|'events'|'albums'|'duplicates'|'memory'|'places'>('home');const [rootId,setRootId]=useState<number|null>(null);
  const [placesFavorite,setPlacesFavorite]=useState(false);
  const [placesViewer,setPlacesViewer]=useState<PlaceQuery|null>(null);
  const [memory,setMemory]=useState<MemoryDay|null>(null);
  const memoryQuery=view==='memory'&&memory?{collapse_portraits:true,capture_day:memory.day,search:'',root_id:null,favorite_only:false,oldest_first:false,group_similar:false}:null;
  const [albumSelection,setAlbumSelection]=useState<number[]|null>(null),[albumId,setAlbumId]=useState<number|null>(null),[albumViewer,setAlbumViewer]=useState<number|null>(null);
  const [eventCreate,setEventCreate]=useState<number[]|null>(null),[eventName,setEventName]=useState('');
  const [eventViewerId,setEventViewerId]=useState<number|null>(null),[forceEventSelect,setForceEventSelect]=useState(0);
  const [eventTargetId,setEventTargetId]=useState<number|null>(null);
  const [search,setSearch]=useState('');const [debounced,setDebounced]=useState('');const [oldest,setOldest]=useState(false);
  const [filters,setFilters]=useState<Filters>(emptyFilters);
  const [groupSimilar,setGroupSimilar]=useState(true),[viewerStack,setViewerStack]=useState<number|null>(null),[stackRevision,setStackRevision]=useState(0);
  const [dateRevision,setDateRevision]=useState(0);
  useEffect(()=>{
    let active=true;
    let timer:ReturnType<typeof setTimeout>;
    const subscription=listen('capture-date-updated',()=>{
      clearTimeout(timer);
      timer=setTimeout(()=>{if(active)setDateRevision(n=>n+1);},150);
    }).catch(()=>()=>{});
    return ()=>{active=false;clearTimeout(timer);void subscription.then(unlisten=>unlisten());};
  },[]);
  const [count,setCount]=useState(0);const [size,setSize]=useState(210);const [revision,setRevision]=useState(0);
  const [videoCount,setVideoCount]=useState(0);
  const [screenshotCount,setScreenshotCount]=useState(0);
  const [hideScreenshots,setHideScreenshots]=useState(false);
  useEffect(()=>{let active=true;videoApi.count().then(n=>{if(active)setVideoCount(n);}).catch(()=>{});return()=>{active=false;};},[revision]);
  useEffect(()=>{let active=true;api.screenshotCount().then(n=>{if(active)setScreenshotCount(n);}).catch(()=>{});return()=>{active=false;};},[revision]);
  const smart=useSmartFolders({filters,search,favoriteOnly:view==='favorites',root:rootId?{id:rootId,label:roots.find(r=>r.id===rootId)?.path??''}:null,revision:`${revision}:${view}`,apply:r=>{setFilters(rulesFilters(r));setSearch(r.search);setDebounced(r.search);setRootId(r.root?.id??null);setView(r.favorite_only?'favorites':'all');setMobile(false);setPhoto(null);}});
  const searchContent=!smart.selected&&(view==='home'||view==='all'||view==='favorites');
  const galleryQuery={collapse_portraits:true,hide_screenshots:hideScreenshots,people_epoch:smart.rules.people_epoch,root_path:smart.selected?smart.rules.root?.label??null:null,group_similar:groupSimilar,search:debounced,search_content:searchContent,favorite_only:view==='favorites',oldest_first:oldest,root_id:rootId,person_ids:filters.people.map(p=>p.id),year:filters.year,month:filters.month,camera:filters.camera?.value??null,place_id:filters.place?Number(filters.place.value):null};
  const [theme,setTheme]=useState<'light'|'dark'>(()=>localStorage.getItem('photobase-theme')==='dark'?'dark':'light');
  const [accent,setAccent]=useState<Accent>(defaultAccent);
  const [settings,setSettings]=useState(false);const [settingsTab,setSettingsTab]=useState<(typeof settingsTabs)[number]>('appearance');
  const [dataDir,setDataDir]=useState('');
  useEffect(()=>{
    if(booted&&dataDir)void invoke('update_window_ready').catch(()=>{});
  },[booted,dataDir]);
  const [welcome,setWelcome]=useState(false);const [guide,setGuide]=useState<number|null>(null);const [savedGuide,setSavedGuide]=useState('new');
  const [photo,setPhoto]=useState<Photo|null>(null);const [error,setError]=useState('');
  const pins=usePins(booted,revision,setError);
  const [currentPersonId,setCurrentPersonId]=useState<number|null>(null);
  const [currentEventId,setCurrentEventId]=useState<number|null>(null);
  const currentPin=pins.items.find(item=>view==='people'&&item.kind==='person'&&item.id===currentPersonId
    ||view==='events'&&item.kind==='event'&&item.id===currentEventId);
  const [pinRoute,setPinRoute]=useState<{person?:Person;event?:PhotoEvent;key:number}|null>(null);
  const navigation=useRef(0);
  async function openPin(item:PinItem){
    const key=++navigation.current;
    try{
      const route=item.kind==='person'?{person:await api.pinnedPerson(item.token)}:{event:await api.pinnedEvent(item.token)};
      if(key!==navigation.current)return;
      smart.leave(()=>{
        setPinRoute({...route,key});setView(item.kind==='person'?'people':'events');
        setRootId(null);setMobile(false);
      });
    }catch(e){if(key===navigation.current){setError(readableError(e));void pins.refresh();}}
  }
  const [viewerScreenshotCategory,setViewerScreenshotCategory]=useState<string|null>(null);
  const [progress,setProgress]=useState<Progress|null>(null);const [scanning,setScanning]=useState(false);const [paused,setPaused]=useState(false);
  const [picking,setPicking]=useState(false);const [mobile,setMobile]=useState(false);
  const sidebarRef=useRef<HTMLElement>(null);
  const mobileMenuRef=useRef<HTMLButtonElement>(null);
  useEffect(()=>{
    if(!mobile)return;
    const sidebar=sidebarRef.current;
    const menu=mobileMenuRef.current;
    if(!menu?.getClientRects().length)return;
    (sidebar?.querySelector<HTMLButtonElement>('[aria-current="page"]')
      ??sidebar?.querySelector<HTMLButtonElement>('nav button'))?.focus();
    return ()=>{
      if(sidebar?.contains(document.activeElement)||document.activeElement===document.body)menu.focus();
    };
  },[mobile]);
  const acceptedJob=useRef(0);const startingJob=useRef(false);
  const [job,setJob]=useState<ScanJob|null>(null);
  useEffect(()=>{document.documentElement.dataset.theme=theme;localStorage.setItem('photobase-theme',theme);},[theme]);
  useEffect(()=>{const tokens=accentTokens(accent,theme);for(const [key,value] of Object.entries(tokens))document.documentElement.style.setProperty(key,String(value));},[accent,theme]);
  useEffect(()=>{const timer=setTimeout(()=>setDebounced(search),180);return()=>clearTimeout(timer);},[search]);
  useEffect(()=>{
    let active=true;
    api.startup().then(result=>{if(!active)return;setGroupSimilar(result.group_similar);if(result.hide_screenshots!=null)setHideScreenshots(result.hide_screenshots);setRoots(result.roots);setTheme(result.theme==='dark'?'dark':'light');setAccent(readAccent(result.accent));setSavedGuide(result.guide);setWelcome(result.guide==='new');setDataDir(result.data_directory);setBooted(true);}).catch(error=>{if(active){setError(readableError(error));setBooted(true);}});
    let timer:ReturnType<typeof setTimeout>;
    let previous='';
    let previousJob=0;
    let lastRefresh={job:0,at:0};
    let rootsRequest=0;
    async function refreshCatalog(id:number){
      lastRefresh={job:id,at:performance.now()};
      const request=++rootsRequest;
      setRevision(n=>n+1);
      try{
        const result=await api.roots();
        if(active&&request===rootsRequest)setRoots(result);
      }catch(e){if(active&&request===rootsRequest)setError(readableError(e));}
    }
    const subscription=listen<number>('scan-catalog-updated',({payload:id})=>{
      if(active&&id>=acceptedJob.current)void refreshCatalog(id);
    }).catch(()=>()=>{});
    async function poll(){try{const value=await api.scanStatus();if(active&&!startingJob.current&&value.id>=acceptedJob.current){
      acceptedJob.current=value.id;
      setJob(old=>!old||value.id>=old.id?value:old);
      const running=['starting','running','paused','cancelling'].includes(value.status);
      setScanning(running);setPaused(value.status==='paused');
      setProgress({status:value.status,candidates:value.processed,added:0,changed:0,unchanged:value.cached,errors:value.errors,elapsed_ms:value.elapsed_ms});
      if(value.id){
        const statusChanged=previousJob!==value.id||previous!==value.status;
        if(lastRefresh.job!==value.id)lastRefresh={job:value.id,at:performance.now()};
        // Object recognition writes search labels. Discovery still emits catalog
        // updates, and labels are picked up when the job pauses or finishes.
        if((statusChanged&&(!running||value.status==='paused'))||
          (running&&value.mode!=='objects'&&performance.now()-lastRefresh.at>1500))void refreshCatalog(value.id);
      }
      previous=value.status;previousJob=value.id;
    }}catch(e){if(active)setError(readableError(e));}finally{if(active)timer=setTimeout(poll,250);}}
    void poll();
    return()=>{active=false;clearTimeout(timer);void subscription.then(unlisten=>unlisten());};
  },[]);
  useEffect(()=>{let active=true;let timer:ReturnType<typeof setTimeout>;const unlisten=listen('stacks-updated',()=>{clearTimeout(timer);timer=setTimeout(()=>{if(active)setStackRevision(n=>n+1);},150);}).catch(()=>()=>{});return()=>{active=false;clearTimeout(timer);void unlisten.then(fn=>fn());};},[]);
  useEffect(()=>{
    if(!booted)return;let active=true;let timer:ReturnType<typeof setTimeout>;let after=0;let changed=false;
    const step=async()=>{try{const result=await api.stackBatch(after);if(!active)return;after=result.next;changed=changed||result.joined>0;if(result.done){if(changed)setStackRevision(n=>n+1);}else timer=setTimeout(()=>void step(),40);}catch(e){if(active)setError(readableError(e));}};
    timer=setTimeout(()=>void step(),250);
    return()=>{active=false;clearTimeout(timer);};
  },[booted,revision]);
  useEffect(()=>{
    if(guide===null)return;
    const element=document.querySelector(`[data-guide="${steps[guide].target}"]`);
    element?.classList.add('guide-highlight');return()=>element?.classList.remove('guide-highlight');
  },[guide]);

  async function saveGuide(value:string){setSavedGuide(value);try{await api.setting('guide',value);}catch(error){setError(readableError(error));}}
  function startGuide(step=0){setSettings(false);setWelcome(false);setGuide(step);void saveGuide(String(step));}
  function stopGuide(){setGuide(null);setWelcome(false);void saveGuide('skipped');}
  function nextGuide(){if(guide===null)return;if(guide===steps.length-1){setGuide(null);void saveGuide('completed');}else{setGuide(guide+1);void saveGuide(String(guide+1));}}
  async function changeTheme(value:'light'|'dark'){const previous=theme;setTheme(value);try{await api.setting('theme',value);}catch(error){setTheme(previous);setError(readableError(error));}}
  async function startJob(paths:string[],mode:string,useCache=true){
    startingJob.current=true;setScanning(true);setPaused(false);
    try{const value=await api.startScanJob(paths,mode,useCache);acceptedJob.current=value.id;setJob(value);}
    catch(e){setScanning(false);setError(readableError(e));throw e;}finally{startingJob.current=false;}
  }
  async function scanRoot(path:string){await startJob([path],'discover');}
  function refreshFolders(){const paths=rootId?roots.filter(root=>root.id===rootId).map(root=>root.path):roots.map(root=>root.path);if(paths.length)void startJob(paths,'discover').catch(()=>{});}
  async function addFolder(){setPicking(true);try{const path=await api.chooseFolder();if(path){setView('all');setRootId(null);setMobile(false);await scanRoot(path);}}catch(error){setError(readableError(error));}finally{setPicking(false);}}
  
  const faceProgress=faces.state?.progress;
  const isFacesActive=!!faceProgress&&['starting','running','pausing','paused','cancelling'].includes(faceProgress.status);
  const isOverallActive=scanning||(!job?.id&&isFacesActive);
  const isOverallPaused=job?.id?paused:faceProgress?.status==='paused';
  const totalArchivePhotos=roots.reduce((acc,r)=>acc+r.count,0);
  const activeTotal=job?.id?(job.stage==='videos'?job.video_total:job.total):(faceProgress?.total||totalArchivePhotos);
  const activeProcessed=job?.id?(job.stage==='videos'?job.video_processed:job.processed):(faceProgress?.processed||0);
  const activePct=activeTotal>0?Math.min(100,Math.round((activeProcessed/activeTotal)*100)):0;

  async function togglePause(){
    try{
      if(scanning){
        await api.control(paused?'resume':'pause',job?.id);
        setPaused(!paused);
      }
      if(isFacesActive&&!job?.id){
        await faces.action(faceProgress?.status==='paused'?'resume':'pause');
      }
    }catch(error){
      setError(readableError(error));
    }
  }

  function navigate(next:'home'|'all'|'favorites'|'people'|'scan'|'videos'|'screenshots'|'events'|'albums'|'duplicates'|'places'){smart.leave(()=>{const key=++navigation.current;setPinRoute(next==='people'||next==='events'?{key}:null);setView(next);setRootId(null);setMobile(false);});}
  const title=smart.selected?smart.selected.name:debounced?'Результаты поиска':rootId?fileName(roots.find(root=>root.id===rootId)?.path||'Папка'):view==='home'?'Последние фотографии':view==='favorites'?'Избранное':view==='scan'?'Сканирование':view==='screenshots'?'Скриншоты':'Все фотографии';
  
  const nav=(<><div className="brand"><img src={logoUrl} alt="" className="brand-logo" width="26" height="26"/><span>Photo Roll</span></div><nav aria-label="Основная навигация">
    <button type="button" aria-current={!smart.selected&&view==='home'&&!rootId?'page':undefined} onClick={()=>navigate('home')}><Home size={21}/>Главная</button>
    <button type="button" aria-current={!smart.selected&&view==='all'&&!rootId?'page':undefined} onClick={()=>navigate('all')}><Images size={21}/>Все фотографии</button>
    <button type="button" aria-current={view==='videos'?'page':undefined} onClick={()=>navigate('videos')}><Film size={21}/>Видео<small>{nf.format(videoCount)}</small></button>
    <button type="button" aria-current={view==='screenshots'?'page':undefined} onClick={()=>navigate('screenshots')}><Crop size={21}/>Скриншоты<small>{nf.format(screenshotCount)}</small></button>
    <button type="button" aria-current={view==='duplicates'?'page':undefined} onClick={()=>navigate('duplicates')}><Copy size={21}/>Дубль</button>
    <button type="button" aria-current={view==='albums'?'page':undefined} onClick={()=>{navigate('albums');setAlbumId(null);}}><Images size={21}/>Альбомы</button>
    <button type="button" aria-current={view==='events'&&!currentPin?'page':undefined} onClick={()=>navigate('events')}><CalendarDays size={21}/>События</button>
    <button type="button" aria-current={view==='people'&&!currentPin?'page':undefined} onClick={()=>navigate('people')}><Users size={21}/>Люди</button>
    <button type="button" aria-current={view==='places'?'page':undefined} onClick={()=>navigate('places')}><MapPin size={21}/>Места</button>
    <button type="button" aria-current={view==='scan'?'page':undefined} onClick={()=>navigate('scan')}><Scan size={21}/>Сканирование</button>
    <button type="button" aria-current={!smart.selected&&view==='favorites'&&!rootId?'page':undefined} onClick={()=>navigate('favorites')}><Heart size={21}/>Избранное</button>
  </nav><PinSidebar items={pins.items} onOpen={openPin} currentToken={currentPin?.token}/><section className="folder-list" aria-label="Подключённые папки"><h2>Папки</h2>{roots.length?roots.map(root=><button type="button" key={root.id} aria-current={!smart.selected&&rootId===root.id?'page':undefined} title={root.path} onClick={()=>smart.leave(()=>{setRootId(root.id);setView('all');setMobile(false);})}><Folder size={18}/><span>{fileName(root.path)}</span><small title={`${nf.format(root.count)} фото · ${nf.format(root.video_count||0)} видео`}>{nf.format(root.count)} фото</small></button>):<p>Подключённые папки появятся здесь.</p>}</section>
    <SmartSidebar model={smart}/>
    <div className="sidebar-bottom">
      <button type="button" className="primary" data-guide="add-folder" onClick={addFolder} disabled={scanning||picking}><FolderPlus size={20}/>{picking?'Выбор папки…':'Добавить папку'}</button>
      <button type="button" data-guide="settings" aria-haspopup="dialog" aria-expanded={settings} onClick={()=>{if(mobile)mobileMenuRef.current?.focus();setSettingsTab('appearance');setSettings(true);setMobile(false);}}><Settings size={20}/>Настройки</button>
      
      {isOverallActive?(
        <div className="sidebar-scan-card" onClick={()=>navigate('scan')} role="button" tabIndex={0} onKeyDown={event=>{if(event.target===event.currentTarget&&['Enter',' '].includes(event.key)){event.preventDefault();navigate('scan');}}}>
          <div className="sidebar-scan-title">
            {isOverallPaused
              ?'Анализ на паузе'
              :job?.stage!=='faces'
              ?(job?.stage==='media'?'Готовим миниатюры…':job?.stage==='videos'?'Готовим видео…':job?.stage==='objects'?'Распознаём объекты и сцены…':'Ищем фото и видео…')
              :`Идёт анализ ${nf.format(activeTotal)} фото`}
          </div>
          <div className="sidebar-scan-progress-row">
            <div className="sidebar-scan-bar">
              <span style={{width:`${activePct}%`}}/>
            </div>
            <span className="sidebar-scan-pct">{activePct}%</span>
          </div>
          <div className="sidebar-scan-actions" onClick={e=>e.stopPropagation()}>
            <button
              type="button"
              className="sidebar-scan-action-btn"
              disabled={faces.pending||['pausing','cancelling'].includes(faceProgress?.status||'')}
              onClick={togglePause}
            >
              {isOverallPaused?<Play size={15}/>:<Pause size={15}/>}
              <span>{isOverallPaused?'Продолжить':'Пауза'}</span>
            </button>
          </div>
        </div>
      ):job?.id&&!isOverallActive?(
        <div className="sidebar-scan-card" onClick={()=>navigate('scan')} role="button" tabIndex={0} onKeyDown={event=>{if(event.target===event.currentTarget&&['Enter',' '].includes(event.key)){event.preventDefault();navigate('scan');}}}>
          <div className="sidebar-scan-title">
            <Check size={16} style={{color:'var(--text-secondary)'}}/>
            <span>{job.status==='completed'?'Сканирование завершено':job.status==='partial'?'Завершено с ошибками':job.status==='cancelled'?'Сканирование остановлено':'Ошибка сканирования'}</span>
          </div>
          <div className="sidebar-scan-progress-row" style={{color:'var(--text-secondary)',fontSize:12}}>
            <span>{nf.format(activeProcessed)} фото</span>
          </div>
        </div>
      ):(
        <div className="sidebar-scan-card idle" onClick={()=>navigate('scan')} role="button" tabIndex={0} title="Перейти к очереди сканирования" onKeyDown={event=>{if(['Enter',' '].includes(event.key)){event.preventDefault();navigate('scan');}}}>
          <div className="sidebar-scan-title idle-title">
            <Scan size={16}/>
            <span>Очередь сканирования</span>
          </div>
        </div>
      )}
    </div></>);

  return <div className="app-shell">
    <aside id="main-sidebar" ref={sidebarRef} className={`sidebar ${mobile?'mobile-open':''}`} onKeyDown={event=>{
      if(mobile&&event.key==='Escape'){event.preventDefault();setMobile(false);}
    }}>{nav}</aside>
    {mobile&&<button type="button" className="sidebar-backdrop" aria-label="Закрыть меню" onClick={()=>setMobile(false)}/>}
    <main className="main-area"><header className="topbar"><button ref={mobileMenuRef} type="button" className="icon-button mobile-menu" aria-label="Открыть меню" aria-controls="main-sidebar" aria-expanded={mobile} onClick={()=>setMobile(!mobile)}><Menu size={20}/></button>
      {view!=='memory'&&view!=='people'&&view!=='scan'&&view!=='albums'&&view!=='duplicates'&&<label className="search-box" data-guide="search"><Search size={19}/><input disabled={smart.pending} name="search" aria-label="Поиск по имени файла или папке" aria-description={searchContent?'После анализа объектов можно искать по содержимому: собака, кошка, дерево, небо.':undefined} placeholder={searchContent?'Файл, папка или содержимое':'Имя файла или папка'} value={search} onChange={event=>setSearch(event.target.value)}/>{search&&<button type="button" className="icon-button compact" aria-label="Очистить поиск" disabled={smart.pending} onClick={()=>setSearch('')}><X size={16}/></button>}</label>}
      <button type="button" onClick={addFolder} disabled={scanning||picking}><FolderPlus size={18}/>Добавить папку</button>
    </header>
    {memoryQuery&&memory?<>
      <div className="page-heading"><button type="button" autoFocus onClick={()=>navigate('home')} aria-label="На Главную"><ArrowLeft size={18}/></button><h1>В этот день · {memoryAge(memory.years)} ({memory.day.slice(0,4)})</h1><span>{nf.format(count)} фото</span></div>
      <Gallery key={memory.day} query={memoryQuery} revision={revision+dateRevision} size={size} onOpen={setPhoto} onCount={setCount} onError={setError} onAddFolder={addFolder}/>
    </>:view==='albums'?<Albums key={albumId??'list'} id={albumId} onSelect={setAlbumId} revision={revision} size={size} onOpen={(p,id)=>{setAlbumViewer(id);setPhoto(p);}} onError={setError}/>:view==='events'?(
      <Events key={pinRoute?.key??'events'} pins={pins} initial={pinRoute?.event} onCurrentChange={setCurrentEventId} onOpen={(p,eventId)=>{setViewerStack(null);setViewerScreenshotCategory(null);setPhoto(p);setEventViewerId(eventId);}} onError={setError} onCreate={()=>{setEventTargetId(null);setView('all');setRootId(null);setForceEventSelect(n=>n+1);}} onAdd={id=>{setEventTargetId(id);setView('all');setRootId(null);setForceEventSelect(n=>n+1);}}/>
    ):view==='people'?(
      <People key={pinRoute?.key??'people'} pins={pins} initial={pinRoute?.person} suggestionRefreshes={suggestionRefreshes} onCurrentChange={setCurrentPersonId} analysisStatus={faces.state?.progress.status||'idle'} onAnalyze={()=>navigate('scan')} onViewPhotos={()=>navigate('all')} onAddFolder={addFolder} onError={setError}/>
    ):view==='screenshots'?(
      <Screenshots revision={revision} onOpenPhoto={(p,category)=>{setViewerStack(null);setViewerScreenshotCategory(category);setPhoto(p);}} onUpdateCount={()=>{api.screenshotCount().then(setScreenshotCount);setRevision(r=>r+1);}} onError={setError}/>
    ):view==='duplicates'?(
      <Duplicates hasRoots={roots.length > 0} onPhotoChanged={()=>setRevision(n=>n+1)}/>
    ):view==='places'?(
      <Suspense fallback={<div className="empty-state" role="status">Открываем карту…</div>}>
        {booted&&<Places query={{...galleryQuery,collapse_portraits:false,group_similar:false,favorite_only:placesFavorite}}
          revision={revision+dateRevision} size={size} favorite={placesFavorite} onFavorite={setPlacesFavorite}
          onOpen={(p,scope)=>{setPlacesViewer(scope);setPhoto(p);}} onError={setError}
          filters={<GalleryFilters value={filters} onChange={setFilters} oldest={oldest} onSort={setOldest} size={size} onSize={setSize}
            revision={revision} extra={!!search||placesFavorite}
            onReset={()=>{setFilters(emptyFilters);setSearch('');setPlacesFavorite(false);}}
            hideScreenshots={hideScreenshots} onToggleHideScreenshots={value=>{setHideScreenshots(value);void api.setting('hide_screenshots',String(value));}}/>}/>}
      </Suspense>
    ):view==='videos'?(
      <Videos roots={roots} revision={revision} search={debounced} scanning={scanning} onRefresh={refreshFolders} onAddFolder={addFolder}/>
    ):view==='scan'?(
      <ScanQueue
        facesModel={faces}
        roots={roots}
        scanning={scanning}
        paused={paused}
        scanProgress={progress}
        onAddFolder={addFolder}
        job={job}
        onStartScan={startJob}
        onCancelScan={async ()=>{await api.control('cancel');}}
        onViewPeople={()=>navigate('people')}
        onError={setError}
      />
    ):(
      <>
        {view==='home'&&!rootId&&!debounced&&<><div className="home-pins"><PinRow kind="person" model={pins} onOpen={openPin}/><PinRow kind="event" model={pins} onOpen={openPin}/></div>{booted&&<Memories revision={revision+dateRevision} onOpen={item=>{setMemory(item);setCount(item.count);setView('memory');}}/>}</>}
        <div className="page-heading"><h1 title={title}>{title}</h1><span>{nf.format(count)} фото</span><button type="button" className="icon-button refresh-button" aria-label={rootId?'Обновить текущую папку':'Обновить подключённые папки'} title="Повторно проверить файлы" disabled={scanning||roots.length===0} onClick={refreshFolders}><RefreshCw size={19}/></button></div>
        <div className="stack-toolbar"><label className="stack-switch"><input type="checkbox" role="switch" checked={groupSimilar} onChange={e=>{const value=e.target.checked;setGroupSimilar(value);void api.setting('group_similar',String(value)).catch(e=>{setGroupSimilar(!value);setError(readableError(e));});}}/>Группировать похожие</label><span>Серии появляются после подготовки миниатюр и EXIF</span></div>
        <fieldset className="smart-filter-fields" disabled={smart.pending}><GalleryFilters value={filters} onChange={setFilters} oldest={oldest} onSort={setOldest} size={size} onSize={setSize} revision={revision} extra={!!(search||rootId)} onReset={()=>{setFilters(emptyFilters);setSearch('');setRootId(null);}} hideScreenshots={hideScreenshots} onToggleHideScreenshots={val=>{setHideScreenshots(val);void api.setting('hide_screenshots',String(val));setRevision(r=>r+1);}}/></fieldset>
        <SmartToolbar model={smart} onRootClear={()=>setRootId(null)} onFavoriteClear={()=>setView('all')}/>
        {booted?<Gallery query={galleryQuery} revision={revision+stackRevision} size={size} onOpen={(p,stackId)=>{setViewerScreenshotCategory(null);setViewerStack(stackId??null);setPhoto(p);setEventViewerId(null);}} onCount={setCount} onError={setError} onAddFolder={addFolder} selectionActions={ids=><button onClick={()=>setAlbumSelection(ids)}>Добавить в альбом</button>} forceSelecting={forceEventSelect>0} selectionActionLabel={eventTargetId!==null?'Добавить в событие':'Создать событие'} onCreateEvent={ids=>{if(eventTargetId!==null){void api.eventChange('add',{id:eventTargetId,ids}).then(()=>{setForceEventSelect(0);setEventTargetId(null);setPinRoute(null);void pins.refresh();setView('events');}).catch(e=>setError(readableError(e)));}else{setEventCreate(ids);setEventName('');}}}/>:<div className="empty-state" role="status">Открываем Photo Roll…</div>}
      </>
    )}
    </main>
    <SmartDialogs model={smart}/>
    {albumSelection&&<AlbumPicker ids={albumSelection} onClose={()=>setAlbumSelection(null)} onSaved={id=>{setAlbumSelection(null);setAlbumId(id);setForceEventSelect(0);setEventTargetId(null);setView('albums');}}/>}
    {eventCreate&&<Dialog title="Создать событие" onClose={()=>setEventCreate(null)}><form onSubmit={async e=>{e.preventDefault();try{await api.eventChange('create',{name:eventName,ids:eventCreate,cover:eventCreate[0]});setEventCreate(null);setForceEventSelect(0);setPinRoute(null);setView('events');}catch(err){setError(readableError(err));}}}><label className="event-create-name">Название<input autoFocus maxLength={120} value={eventName} onChange={e=>setEventName(e.target.value)} required/></label><p>Фотографий: {eventCreate.length}. Оригиналы останутся на местах.</p><div className="dialog-actions"><button type="button" onClick={()=>setEventCreate(null)}>Отмена</button><button className="primary" type="submit" disabled={!eventName.trim()}>Создать событие</button></div></form></Dialog>}
    {error&&<div className="error-banner" role="alert"><span>{error}</span><button type="button" className="icon-button" aria-label="Закрыть сообщение" onClick={()=>setError('')}><X size={18}/></button></div>}
    {welcome&&<Dialog title="Добро пожаловать в Photo Roll" onClose={stopGuide} className="welcome-dialog"><div className="welcome-content"><img src={logoUrl} alt="Photo Roll" className="welcome-logo" width="48" height="48"/><p>Подключите папки, просматривайте фотографии и находите нужные снимки. Короткий гайд покажет основные действия.</p><p className="muted">Фотографии остаются на вашем компьютере.</p></div><div className="dialog-actions"><button type="button" onClick={stopGuide}>Пропустить</button><button type="button" className="primary" onClick={()=>startGuide()}>Начать знакомство<ArrowRight size={17}/></button></div></Dialog>}
    {settings&&<Dialog title="Настройки" onClose={()=>setSettings(false)} className="settings-dialog">
      <div className="settings-tabs" role="tablist" aria-label="Раздел настроек" onKeyDown={navigateChoices}>
        {settingsTabs.map(tab=><button type="button" key={tab} id={`settings-${tab}-tab`} role="tab"
          tabIndex={settingsTab===tab?0:-1} aria-selected={settingsTab===tab} aria-controls={`settings-${tab}-panel`}
          onClick={()=>setSettingsTab(tab)}><ChoiceLabel>{settingsLabels[tab]}</ChoiceLabel></button>)}
      </div>
      <UpdateSettings active={settingsTab==='updates'} updates={updates}/>
      {settingsTab==='appearance'?(
        <section className="settings-content" role="tabpanel" id="settings-appearance-panel" aria-labelledby="settings-appearance-tab">
          <h3>Тема оформления</h3>
          <p>Выберите удобный вид приложения. Фотографии сохраняют свои цвета.</p>
          <div className="theme-options">
            <label><input type="radio" name="theme" value="light" checked={theme==='light'} onChange={()=>void changeTheme('light')}/><Sun size={22}/><span>Светлая</span></label>
            <label><input type="radio" name="theme" value="dark" checked={theme==='dark'} onChange={()=>void changeTheme('dark')}/><Moon size={22}/><span>Тёмная</span></label>
          </div>
          <AccentEditor saved={accent} theme={theme} onSaved={setAccent}/>
        </section>
      ):settingsTab==='storage'?(
        <div id="settings-storage-panel" role="tabpanel" aria-labelledby="settings-storage-tab" className="settings-content storage-settings-panel">
          <StorageSettings
            dataDirectory={dataDir}
            scanning={isOverallActive}
            onReset={()=>{
              smart.reset();resetFaceImages();navigation.current++;setPinRoute(null);
              setSuggestionRefreshes({});
              setRoots([]);
              setCount(0);
              setPhoto(null);
              setRootId(null);
              setView('home');
              setRevision(n=>n+1);
              setJob(null);
              setProgress(null);
              setScanning(false);
              setPaused(false);
              void api.startup().then(result=>{setRoots(result.roots);setDataDir(result.data_directory);});
            }}
          />
        </div>
      ):settingsTab==='help'&&(
        <section className="settings-content" role="tabpanel" id="settings-help-panel" aria-labelledby="settings-help-tab">
          <SupportSettings/>
          <h3>Быстрый старт</h3>
          <p>Подключение папки, ход сканирования, просмотр, поиск и оформление.</p>
          <div className="help-actions">
            {/^[0-4]$/.test(savedGuide)&&<button type="button" onClick={()=>startGuide(Number(savedGuide))}>Продолжить знакомство</button>}
            <button type="button" onClick={()=>startGuide()}>Начать заново</button>
          </div>
          <ol className="help-topics">
            {steps.map((step,index)=><li key={step.target}><button type="button" onClick={()=>startGuide(index)}>{step.title}<ArrowRight size={16}/></button></li>)}
          </ol>
          <p className="muted">Наведите указатель на фотографию или используйте клавишу Tab, чтобы открыть доступные действия. Избранное сохраняется между запусками.</p>
        </section>
      )}
    </Dialog>}
    {guide!==null&&<section className="guide-popover" aria-label="Быстрый старт"><div className="guide-meta"><span>Шаг {guide+1} из {steps.length}</span><button type="button" className="icon-button compact" aria-label="Закрыть гайд и сохранить шаг" onClick={()=>setGuide(null)}><X size={17}/></button></div><h2>{steps[guide].title}</h2><p>{steps[guide].text}</p><div className="guide-actions"><button type="button" className="text-button" onClick={stopGuide}>Пропустить</button><div><button type="button" className="icon-button" aria-label="Предыдущий шаг" disabled={guide===0} onClick={()=>{setGuide(guide-1);void saveGuide(String(guide-1));}}><ArrowLeft size={17}/></button><button type="button" className="primary" onClick={nextGuide}>{guide===steps.length-1?'Готово':'Далее'}{guide===steps.length-1?<Check size={17}/>:<ArrowRight size={17}/>}</button></div></div></section>}
    {photo&&<Viewer photo={photo} revision={memoryQuery||placesViewer?revision+dateRevision:0} query={placesViewer??memoryQuery??(albumViewer?albumQuery(albumViewer):eventViewerId?{search:"",favorite_only:false,oldest_first:false,root_id:null,event_id:eventViewerId,group_similar:false}:viewerScreenshotCategory?{search:"",favorite_only:false,oldest_first:false,root_id:null,group_similar:false,screenshot_category:viewerScreenshotCategory}:viewerStack?{search:"",favorite_only:false,oldest_first:oldest,root_id:null,stack_id:viewerStack,group_similar:false,collapse_portraits:true}:{...galleryQuery,group_similar:false})} onClose={()=>{setPhoto(null);setPlacesViewer(null);setAlbumViewer(null);setViewerScreenshotCategory(null);setEventViewerId(null);}} onChanged={()=>setRevision(n=>n+1)} onError={setError}/>}
    <button type="button" className="floating-help" aria-label="Открыть помощь" title="Быстрый старт" onClick={()=>{setSettingsTab('help');setSettings(true);}}><HelpCircle size={20}/></button>
  </div>;
}
