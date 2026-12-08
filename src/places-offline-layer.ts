import {VectorTile} from '@mapbox/vector-tile';
import type {VectorTileFeature} from '@mapbox/vector-tile';
import Pbf from 'pbf';
import {GridLayer} from 'leaflet';
import type {Coords,DoneCallback,Map as LeafletMap} from 'leaflet';
import {offlineMaps,OFFLINE_MIN_ZOOM,OFFLINE_MAX_ZOOM,tileCoverage} from './offline-maps-api';
import type {OfflineRegion} from './offline-maps-api';

const SIZE=256;
type Point={x:number;y:number};
type Shape={paths:Point[][];type:number;properties:VectorTileFeature['properties']};
type Shapes=Map<string,Shape[]>;
type Palette=ReturnType<typeof palette>;

const fillLayers=['land','sites','ocean','water_polygons','street_polygons','buildings'];
const lineLayers=['boundaries','water_lines','ferries','public_transport','streets','bridges'];
const labelLayers=['place_labels','water_polygons_labels','water_lines_labels','street_labels_points','street_labels','addresses'];
const wanted=[...new Set([...fillLayers,...lineLayers,...labelLayers])];

function palette(element:HTMLElement){
  const css=getComputedStyle(element);
  const color=(key:string)=>css.getPropertyValue(`--places-${key}`).trim();
  return {land:color('land'),water:color('water'),park:color('park'),urban:color('urban'),
    ink:color('city-ink'),halo:color('city-halo'),rail:color('rail'),edge:color('line'),
    arterial:color('major-road'),road:color('road')};
}

function decode(bytes:ArrayBuffer):Shapes{
  const vector=new VectorTile(new Pbf(bytes));
  const result:Shapes=new Map();
  for(const name of wanted){
    const layer=vector.layers[name];
    if(!layer)continue;
    const shapes:Shape[]=[];
    for(let i=0;i<layer.length;i++){
      const feature=layer.feature(i);
      const paths=feature.loadGeometry().map(path=>path.map(p=>({x:p.x/feature.extent,y:p.y/feature.extent})));
      shapes.push({paths,type:feature.type,properties:feature.properties});
    }
    result.set(name,shapes);
  }
  return result;
}

function draw(
  ctx:CanvasRenderingContext2D,shapes:Shapes,colors:Palette,zoom:number,scale:number,offsetX:number,offsetY:number,
){
  const project=(point:Point)=>({x:(point.x*scale-offsetX)*SIZE,y:(point.y*scale-offsetY)*SIZE});
  const trace=(shape:Shape)=>{
    ctx.beginPath();
    for(const path of shape.paths){
      for(let i=0;i<path.length;i++){
        const {x,y}=project(path[i]);
        if(i===0)ctx.moveTo(x,y);
        else ctx.lineTo(x,y);
      }
      if(shape.type===3)ctx.closePath();
    }
  };
  ctx.fillStyle=colors.land;
  ctx.fillRect(0,0,SIZE,SIZE);
  for(const layer of fillLayers){
    for(const feature of shapes.get(layer)??[]){
      if(feature.type!==3)continue;
      const kind=String(feature.properties.kind??'');
      ctx.fillStyle=layer==='ocean'||layer==='water_polygons'?colors.water
        :layer==='buildings'?colors.urban
        :layer==='land'?colors.land
        :layer==='street_polygons'?colors.road
        :['residential','industrial','commercial','retail','parking','cemetery'].includes(kind)?colors.urban:colors.park;
      trace(feature);
      ctx.fill('evenodd');
    }
  }
  ctx.lineJoin='round';
  ctx.lineCap='round';
  for(const layer of lineLayers){
    for(const feature of shapes.get(layer)??[]){
      if(feature.type!==2)continue;
      const kind=String(feature.properties.kind??'');
      const rail=layer==='public_transport'||['rail','light_rail','tram','subway'].includes(kind);
      const road=!rail&&(layer==='streets'||layer==='bridges');
      const major=road&&/^(motorway|trunk|primary|secondary)/.test(kind);
      const path=road&&/^(footway|path|steps|cycleway|track)/.test(kind);
      if(feature.properties.tunnel===true&&zoom<16)continue;
      ctx.strokeStyle=major?colors.arterial:road?colors.road:rail?colors.rail:
        layer==='water_lines'||layer==='ferries'?colors.water:colors.edge;
      ctx.lineWidth=major?(zoom>=15?3:2):path?0.8:road&&zoom>=15?1.7:1;
      ctx.setLineDash(rail||path||layer==='boundaries'||layer==='ferries'?[3,3]:[]);
      trace(feature);
      ctx.stroke();
    }
  }
  ctx.setLineDash([]);
  ctx.textBaseline='middle';
  ctx.textAlign='center';
  ctx.lineWidth=3;
  const occupied:{x:number;y:number;half:number}[]=[];
  const named=new Set<string>();
  for(const layer of labelLayers){
    for(const feature of shapes.get(layer)??[]){
      if(layer==='addresses'&&zoom<17)continue;
      const name=feature.properties.name_ru??feature.properties.name??feature.properties.housenumber;
      if(typeof name!=='string'||!name.trim()||named.has(name))continue;
      const size=layer==='addresses'?9:layer.startsWith('street')?11:12;
      ctx.font=`600 ${size}px system-ui`;
      const half=Math.min(ctx.measureText(name).width,150)/2+4;
      for(const path of feature.paths){
        const middle=path[Math.floor(path.length/2)];
        if(!middle)continue;
        const {x,y}=project(middle);
        if(x<half||x>SIZE-half||y<8||y>SIZE-8||
          occupied.some(label=>Math.abs(label.x-x)<half+label.half&&Math.abs(label.y-y)<14))continue;
        ctx.strokeStyle=colors.halo;
        ctx.fillStyle=colors.ink;
        ctx.strokeText(name,x,y,150);
        ctx.fillText(name,x,y,150);
        occupied.push({x,y,half});
        named.add(name);
        break;
      }
    }
  }
}

export function offlineLayer(map:LeafletMap,regions:OfflineRegion[]){
  const element=map.getContainer();
  const cache=new Map<string,Promise<Shapes|null>>();
  let colors=palette(element);
  let current=0;
  const waiting:(()=>void)[]=[];
  function load(ids:string[],z:number,x:number,y:number){
    const key=`${ids.join(',')}:${z}/${x}/${y}`;
    const existing=cache.get(key);
    if(existing)return existing;
    const task=new Promise<Shapes|null>((resolve,reject)=>{
      const request=()=>{
        current++;
        void offlineMaps.tile(ids,z,x,y).then(bytes=>resolve(bytes.byteLength?decode(bytes):null),reject)
          .catch(reject).finally(()=>{current--;waiting.shift()?.();});
      };
      if(current<4)request();
      else waiting.push(request);
    });
    cache.set(key,task);
    void task.catch(()=>cache.delete(key));
    if(cache.size>64)cache.delete(cache.keys().next().value!);
    return task;
  }
  // Use native-size canvases at every Leaflet zoom. Above z14 we draw a
  // crop of its vector tile, keeping line widths and labels readable.
  class OfflineLayer extends GridLayer {
    createTile({x,y,z}:Coords,done:DoneCallback){
      const tile=document.createElement('canvas');
      const ratio=Math.min(2,window.devicePixelRatio||1);
      tile.width=tile.height=SIZE*ratio;
      const portions=regions.map(region=>({id:region.id,rects:tileCoverage(region,z,x,y)})).filter(item=>item.rects.length);
      if(!portions.length){queueMicrotask(()=>done(undefined,tile));return tile;}
      const sourceZoom=Math.min(z,OFFLINE_MAX_ZOOM);
      const scale=2**(z-sourceZoom);
      void load(portions.map(item=>item.id),sourceZoom,Math.floor(x/scale),Math.floor(y/scale)).then(shapes=>{
        const ctx=tile.getContext('2d');
        if(shapes&&ctx){
          ctx.scale(ratio,ratio);
          ctx.beginPath();
          for(const {rects} of portions){
            for(const {left,top,width,height} of rects)ctx.rect(left*SIZE,top*SIZE,width*SIZE,height*SIZE);
          }
          ctx.clip();
          draw(ctx,shapes,colors,z,scale,x%scale,y%scale);
          tile.dataset.offlineTile=`${z}/${x}/${y}`;
        }
        done(undefined,tile);
      }).catch(error=>done(error,tile));
      return tile;
    }
  }
  const layer=new OfflineLayer({tileSize:SIZE,pane:'places-offline',minZoom:OFFLINE_MIN_ZOOM,
    keepBuffer:1,updateWhenIdle:true}).addTo(map);
  const theme=element.closest('[data-theme]');
  const observer=new MutationObserver(()=>{colors=palette(element);layer.redraw();});
  if(theme)observer.observe(theme,{attributes:true,attributeFilter:['data-theme']});
  return ()=>{
    observer.disconnect();
    layer.remove();
    cache.clear();
  };
}
