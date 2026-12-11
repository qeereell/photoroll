import {invoke,convertFileSrc} from '@tauri-apps/api/core';
import type {MapBounds} from './places-api';
export interface Details {width:number;height:number;taken_at:string|null;make:string|null;model:string|null;latitude:number|null;longitude:number|null;orientation:number}
export interface StackInfo {id:number;total:number;matching:number;cover_id:number}
export interface Photo {stack?:StackInfo;portrait_other_id?:number;id:number;capture_day?:string|null;path:string;size_bytes:number;modified_ns:string;content_revision:number;favorite:boolean;details:Details|null}
export interface Portrait {id:number;preferred_id:number;blurred:Photo|null;sharp:Photo|null}
type PortraitVersion=Pick<Photo,'id'|'content_revision'>;
type PortraitChange={action:'link';stack_id:number;blurred:PortraitVersion;sharp:PortraitVersion}
  |{action:'prefer';pair_id:number;photo_id:number}
  |{action:'unlink';pair_id:number};
export interface Root {id:number;path:string;count:number;video_count:number}
export interface Album {id:number;name:string;cover_id:number|null;photo_count:number}
export interface PhotoEvent{id:number;name:string;cover_id:number|null;photo_count:number;first_day:string|null;last_day:string|null;places:string[];participants:string[]}
export type PinKind='event'|'person';
export interface PinItem {kind:PinKind;token:string;id:number;name:string;image_id:number|null;portrait_file:string|null}
export type PinChange={action:'add';id:number}|{action:'remove';token:string}|{action:'move';token:string;target:string};
export interface EventPhoto{id:number;path:string;taken_at:string|null}
export interface MemoryDay {day:string; years:number; count:number; cover_id:number; cover_revision:number}
export interface Query {bounds?:MapBounds;capture_day?:string;hide_screenshots?:boolean;screenshot_category?:string;album_id?:number|null;event_id?:number|null;people_epoch?:string|null;root_path?:string|null;group_similar?:boolean;collapse_portraits?:boolean;stack_id?:number|null;offset:number;limit:number;search:string;search_content?:boolean;favorite_only:boolean;oldest_first:boolean;root_id:number|null;person_id?:number|null;person_ids?:number[];year?:number|null;month?:number|null;camera?:string|null;place_id?:number|null}
export interface DayGroup {day:string|null;count:number;originals?:number}
export interface FilterOption {value:string;label:string;count:number}
export interface PhotoPage {total:number;offset:number;items:Photo[]}
export interface Neighbors {previous:Photo|null;next:Photo|null}
export interface Preview {path:string;details:Details;cache_hit:boolean}
export interface ScreenshotItem {photo:Photo;score:number;category:string;state:string;triggers_matched:string[];evaluated_at_ms:number}
export interface CategoryCounts {all:number;pc_windows:number;mobile_ios:number;mobile_android:number;other:number}
export interface ScreenshotPage {total:number;offset:number;items:ScreenshotItem[];count_by_category:CategoryCounts}
export interface TrashResult {deleted_ids:number[];failed_ids:number[];errors:string[]}
export interface Progress {status:string;candidates:number;added:number;changed:number;unchanged:number;errors:number;elapsed_ms:number}
export interface ScanJob {video_total:number;video_processed:number;video_errors:number;id:number;mode:string;stage:string;media_errors:number;face_errors:number;analyzed:number;faces:number;status:string;total:number;processed:number;cached:number;errors:number;elapsed_ms:number;issues:string[];roots:{id:number;total:number;processed:number;errors:number}[]}
export interface FaceProgress {status:string;total:number;processed:number;analyzed:number;cached:number;errors:number;faces:number;elapsed_ms:number;issues:string[]}
export interface FaceState {assets:{directory:string;available:boolean;missing:string[]};progress:FaceProgress}
export const api={
  memoryDays:(today:string)=>invoke<MemoryDay[]>('memory_days',{today}),
  pins:()=>invoke<PinItem[]>('pin_list'),
  pinChange:(kind:PinKind,change:PinChange)=>invoke<void>('pin_change',{kind,change}),
  pinnedPerson:(token:string)=>invoke<Person>('pin_open',{kind:'person',token}),
  pinnedEvent:(token:string)=>invoke<PhotoEvent>('pin_open',{kind:'event',token}),
  albums:()=>invoke<Album[]>('album_list'),
  albumChange:(action:'create'|'add'|'exclude'|'rename'|'cover'|'delete',args:{id?:number;name?:string;ids?:number[]})=>invoke<number>('album_change',{action,...args}),
  events:()=>invoke<PhotoEvent[]>('event_list'),
  eventPhotos:(id:number,offset=0,limit=100)=>invoke<EventPhoto[]>('event_photos',{id,offset,limit}),
  eventChange:(action:'create'|'rename'|'cover'|'add'|'exclude'|'delete',args:{id?:number;name?:string;cover?:number;ids?:number[];photo?:number})=>invoke<PhotoEvent|null>('event_change',{action,...args}),
  stackBatch:(after:number)=>invoke<{next:number;done:boolean;analyzed:number;joined:number;unavailable:number}>('stack_batch',{after}),
  stackChange:(stack_id:number,action:'cover'|'exclude'|'dissolve',photo_id:number|null=null)=>invoke<void>('stack_change',{change:{stack_id,action,photo_id}}),
  portrait:(id:number)=>invoke<Portrait|null>('portrait_for_photo',{id}),
  portraitChange:(change:PortraitChange)=>invoke<void>('portrait_change',{change}),
  person:(person_id:number)=>invoke<Person>('people_query',{query:{mode:'person_record',person_id}}),
  photo:(id:number)=>invoke<Photo>('photo',{id}),
  existingPhotoIds:(ids:number[])=>invoke<number[]>('existing_photo_ids',{ids}),
  people:(query:PeopleQuery)=>invoke<Page<Person>>('people_query',{query:{...query,mode:'people'}}),
  peopleSummary:()=>invoke<PeopleSummary>('people_query',{query:{mode:'summary'}}),
  peopleFaces:(query:PeopleQuery)=>invoke<Page<Face>>('people_query',{query}),
  clusters:(threshold?:number)=>invoke<FaceCluster[]>('people_query',{query:{mode:'clusters',threshold}}),
  clusterOverview:()=>invoke<ClusterOverview>('people_query',{query:{mode:'cluster_overview'}}),
  photoMatch:(face_id:number)=>invoke<PhotoMatch>('people_query',{query:{mode:'photo_match',face_id}}),
  latestPeopleBatch:()=>invoke<PeopleBatch|null>('people_query',{query:{mode:'latest_batch'}}),
  suggestions:(person_id:number,after=0,include_weak=false)=>invoke<Suggestions>('people_query',{query:{mode:'suggestions',person_id,after,include_weak}}),
  profileSuggestion:(person_id:number)=>invoke<ProfileSuggestion>('people_query',{query:{mode:'profile_suggestion',person_id}}),
  assignableFaces:(person_id:number,face_ids:number[])=>invoke<number[]>('people_query',{query:{mode:'assignable_faces',person_id,face_ids}}),
  peopleChange:(change:PeopleChange)=>invoke<number|null>('people_change',{change}),
  faceImage:(faceId:number,crop?:number[],personId?:number)=>invoke<string>('face_image',{faceId,crop:crop||null,personId:personId??null}),
  faceStatus:()=>invoke<FaceState>('face_status'),
  startFaces:()=>invoke<FaceProgress>('start_faces'),
  controlFaces:(action:'pause'|'resume'|'cancel')=>invoke<FaceProgress>('control_faces',{action}),
  startup:()=>invoke<{roots:Root[];theme:string;guide:string;accent:string|null;group_similar:boolean;hide_screenshots:boolean;data_directory:string;default_data_directory:string}>('startup'),
  photos:(query:Query)=>invoke<PhotoPage>('photos',{query}),
  galleryGroups:(query:Omit<Query,'offset'|'limit'>)=>invoke<DayGroup[]>('gallery_groups',{query}),
  galleryOptions:(query:{kind:string;search?:string;offset?:number;year?:number|null})=>invoke<FilterOption[]>('gallery_options',{query}),
  neighbors:(id:number,query:Omit<Query,'offset'|'limit'>)=>invoke<Neighbors>('photo_neighbors',{id,query}),
  roots:()=>invoke<Root[]>('roots'),
  chooseFolder:()=>invoke<string|null>('choose_folder'),
  scan:(root:string)=>invoke<ScanJob>('start_scan',{root}),
  scanStatus:()=>invoke<ScanJob>('scan_status'),
  startScanJob:(paths:string[],mode:string,useCache:boolean)=>invoke<ScanJob>('start_scan_job',{paths,mode,useCache}),
  control:(action:'pause'|'resume'|'cancel',jobId?:number)=>invoke<ScanJob>('control_scan',{action,jobId:jobId??null}),
  preview:(id:number,edge:512|2048)=>invoke<Preview>('preview',{id,edge}),
  original:(id:number)=>invoke<string>('original',{id}),
  favorite:(id:number,value:boolean)=>invoke<Photo>('favorite',{id,value}),
  setting:(key:'theme'|'guide'|'accent'|'group_similar'|'hide_screenshots',value:string)=>invoke<void>('setting',{key,value}),
  screenshotCount:()=>invoke<number>('screenshot_count'),
  screenshotList:(category?:string,offset=0,limit=100)=>invoke<ScreenshotPage>('screenshot_list',{category:category||null,offset,limit}),
  screenshotAction:(photoId:number,action:'mark_not_screenshot'|'mark_as_screenshot'|'reset_auto')=>invoke<void>('screenshot_action',{photoId,action}),
  screenshotBatchTrash:(photoIds:number[])=>invoke<TrashResult>('screenshot_batch_trash',{photoIds}),
  storageUsage:()=>invoke<StorageUsage>('storage_usage'),
  clearThumbnailCache:()=>invoke<StorageUsage>('clear_thumbnail_cache'),
  resetCatalogData:()=>invoke<StorageUsage>('reset_catalog_data'),
};
export interface StorageUsage {
  thumbnail_cache_bytes: number;
  database_bytes: number;
  total_bytes: number;
}
export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return '0 Б';
  const units = ['Б', 'КБ', 'МБ', 'ГБ', 'ТБ'];
  const k = 1024;
  const i = Math.max(0, Math.min(units.length - 1, Math.floor(Math.log(bytes) / Math.log(k))));
  const value = bytes / Math.pow(k, i);
  return `${value.toLocaleString('ru-RU', {
    minimumFractionDigits: 0,
    maximumFractionDigits: i === 0 ? (value < 1 ? 2 : 0) : value < 10 ? 2 : 1,
  })} ${units[i]}`;
}
export interface Page<T>{total:number;offset:number;items:T[]}
export interface Person{id:number;name:string;photo_count:number;portrait_face:number|null;portrait_file:string|null;review_count:number}
export interface Face{id:number;photo_id:number;path:string;content_revision:number;width:number;height:number;bounds:number[];person_id:number|null;person_name:string|null;current:boolean;decision:string|null;score:number|null;not_face:boolean;reference:boolean}
export interface NamedMatch{id:number;name:string}
export interface ReviewMember{face_id:number;photo_id:number;path:string;candidate_id:number|null}
export interface PeopleBatch{id:number;photo_count:number}
export interface PhotoMatch{candidate:NamedMatch|null;extras:ReviewMember[]}
export interface FaceCluster{id:number;representative_face_id:number;representative_photo_id:number;representative_path:string;face_ids:number[];photo_ids:number[];count:number;avg_score:number;members:ReviewMember[];candidate:NamedMatch|null;mixed:boolean}
export interface ClusterOverview {
  profiles:{person:NamedMatch;representative_face_id:number;face_count:number;photo_count:number}[];
  groups:FaceCluster[];
}
export interface PeopleSummary{photos:number;analyzed:number;unknown:number;review:number}
export interface PeopleQuery{mode?:string;offset?:number;limit?:number;search?:string;person_id?:number|null;photo_id?:number|null;threshold?:number}
export interface Suggestions{items:Face[];next:number|null;examined:number;reference_count:number;negative_count:number;eligible:number;minimum_score:number;pipeline:string|null}
export interface ProfileSuggestion{items:Face[];preselected_face_ids:number[];source_count:number}
export interface SuggestionRefresh{person_id:number;revision:number;new_photo_count:number}
export type PeopleChange={action:'apply_profile_suggestion';profile_id:number;person_id:number;face_ids:number[];rejected_face_ids:number[]}|{action:'clear_rejection';face_id:number;person_id:number}|{action:'correct';face_id:number;source:number;target:number|null;name:string|null}|{action:'not_face';face_id:number;value:boolean}|{action:'create';name:string;face_id:number|null}|{action:'rename';person_id:number;name:string}|{action:'decide';face_id:number;person_id:number;decision:'confirmed'|'rejected'|'unsure'}|{action:'remove';face_id:number}|{action:'merge';source:number;target:number}|{action:'relink';old_face:number;new_face:number}|{action:'batch_assign';face_ids:number[];person_id:number|null;name:string|null;direct_face_id?:number}|{action:'name_face';face_id:number;person_id:number|null;name:string|null}|{action:'undo_batch';batch_id:number}|{action:'reject_hint'|'confirm_assigned';face_id:number;person_id:number};
export const assetUrl=(path:string)=>convertFileSrc(path);
export const fileName=(path:string)=>path.split(/[\\/]/).filter(Boolean).at(-1)||path;
export const readableError=(error:unknown)=>typeof error==='string'?error:'Не удалось выполнить действие. Попробуйте ещё раз.';
