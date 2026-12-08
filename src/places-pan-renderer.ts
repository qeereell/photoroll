import {SVG} from 'leaflet';
import type {LeafletEvent,Map as LeafletMap,Point} from 'leaflet';

type RendererEvents=Record<string,(event:LeafletEvent)=>void>;
const leafletEvents=(SVG.prototype as SVG&{getEvents():RendererEvents}).getEvents;

/** Leaflet's SVG clip bounds normally move only after a drag has ended. */
export class PlacesPanRenderer extends SVG {
  constructor(private readonly leaflet:LeafletMap,pane='overlayPane'){
    super({padding:.45,pane});
  }

  getEvents():RendererEvents{
    const map=this.leaflet;
    const events=leafletEvents.call(this);
    let origin:Point|null=null;
    let zoom=map.getZoom();
    const refresh=(event:LeafletEvent)=>{
      origin=map.containerPointToLayerPoint([0,0]);
      zoom=map.getZoom();
      events.moveend.call(this,event);
    };
    return {...events,moveend:refresh,move:(event:LeafletEvent)=>{
      if(map.getZoom()!==zoom)return;
      const current=map.containerPointToLayerPoint([0,0]);
      const size=map.getSize();
      if(!origin||Math.abs(current.x-origin.x)>size.x*.22||Math.abs(current.y-origin.y)>size.y*.22){
        refresh(event);
      }
    }};
  }
}
