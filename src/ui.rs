use std::borrow::Cow;
use std::fs;
use std::path::Path;
use wry::http::{header::CONTENT_TYPE, Request, Response, StatusCode};

pub const CHROME_HTML: &str = include_str!("../ui/chrome.html");
pub const TOKENS_CSS: &str = include_str!("../ui/tokens.css");
pub const MOTION_JS: &str = include_str!("../ui/motion.js");

/// Serves `sift://` internal UI files and user-picked local theme images.
pub fn handle_custom_protocol(
    req: Request<Vec<u8>>,
    theme_image_path: Option<&str>,
) -> Response<Cow<'static, [u8]>> {
    let uri = req.uri().to_string();
    let path = req.uri().path();

    if path == "/chrome" || path == "/chrome.html" || uri.ends_with("/chrome") {
        return Response::builder()
            .status(StatusCode::OK)
            .header(CONTENT_TYPE, "text/html; charset=utf-8")
            .body(Cow::Borrowed(CHROME_HTML.as_bytes()))
            .unwrap();
    }
    if path == "/tokens.css" || uri.ends_with("/tokens.css") {
        return Response::builder()
            .status(StatusCode::OK)
            .header(CONTENT_TYPE, "text/css; charset=utf-8")
            .body(Cow::Borrowed(TOKENS_CSS.as_bytes()))
            .unwrap();
    }
    if path == "/motion.js" || uri.ends_with("/motion.js") {
        return Response::builder()
            .status(StatusCode::OK)
            .header(CONTENT_TYPE, "application/javascript; charset=utf-8")
            .body(Cow::Borrowed(MOTION_JS.as_bytes()))
            .unwrap();
    }
    if path.starts_with("/theme-image") {
        if let Some(p) = theme_image_path {
            if let Ok(bytes) = fs::read(Path::new(p)) {
                let mime = guess_image_mime(p);
                return Response::builder()
                    .status(StatusCode::OK)
                    .header(CONTENT_TYPE, mime)
                    .body(Cow::Owned(bytes))
                    .unwrap();
            }
        }
    }

    Response::builder()
        .status(StatusCode::NOT_FOUND)
        .header(CONTENT_TYPE, "text/plain")
        .body(Cow::Borrowed(b"Not found".as_slice()))
        .unwrap()
}

fn guess_image_mime(path: &str) -> &'static str {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".png") {
        "image/png"
    } else if lower.ends_with(".webp") {
        "image/webp"
    } else if lower.ends_with(".gif") {
        "image/gif"
    } else if lower.ends_with(".svg") {
        "image/svg+xml"
    } else {
        "image/jpeg"
    }
}

/// Extension flyout menu (opened from the toolbar puzzle button). `__EXT_DATA__` is replaced with
/// the JSON list of extensions; all text is inserted with `textContent`, never as HTML.
pub const EXT_MENU_HTML: &str = r#"<!doctype html><html><head><meta charset="utf-8">
<style>
:root{color-scheme:light dark}
*{box-sizing:border-box}
html,body{margin:0;height:100%}
body{font:13px system-ui,"Segoe UI",sans-serif;background:Canvas;color:CanvasText;border:1px solid color-mix(in srgb,CanvasText 20%,transparent);border-radius:10px;overflow:hidden;display:flex;flex-direction:column;user-select:none}
#list{flex:1;overflow:auto;padding:6px}
.row{display:flex;align-items:center;gap:10px;padding:8px 10px;border-radius:8px}
.row.act{cursor:pointer}
.row.act:hover{background:color-mix(in srgb,CanvasText 9%,transparent)}
.row.off{opacity:.5}
.ico{width:20px;height:20px;flex:none;border-radius:4px;object-fit:contain;display:grid;place-items:center;background:color-mix(in srgb,CanvasText 10%,transparent);font-weight:600;font-size:11px}
img.ico{background:none}
.name{flex:1;min-width:0;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
.sub{font-size:11px;opacity:.6}
button{font:inherit;color:inherit;background:transparent;border:1px solid color-mix(in srgb,CanvasText 22%,transparent);border-radius:6px;padding:3px 9px;cursor:pointer}
button:hover{background:color-mix(in srgb,CanvasText 10%,transparent)}
#foot{padding:8px;border-top:1px solid color-mix(in srgb,CanvasText 14%,transparent);display:flex;justify-content:flex-end}
.empty{padding:18px 12px;opacity:.7}
</style></head><body><div id="list"></div><div id="foot"><button id="manage">Manage extensions</button></div>
<script>
const EXT=__EXT_DATA__;
const send=function(o){try{window.chrome.webview.postMessage(JSON.stringify(o));}catch(e){}};
const list=document.getElementById('list');
function el(tag,cls,text){const e=document.createElement(tag);if(cls)e.className=cls;if(text!==undefined)e.textContent=text;return e;}
if(!EXT.length){list.appendChild(el('div','empty','No extensions installed.'));}
EXT.forEach(function(x){
  const canPopup=!!(x.enabled&&x.nativeId&&x.popup);
  const canOpts=!!(x.enabled&&x.nativeId&&x.options);
  const row=el('div','row'+(x.enabled?'':' off')+((canPopup||canOpts)?' act':''));
  let ic;
  if(x.icon){ic=el('img','ico');ic.src=x.icon;ic.alt='';}
  else{ic=el('div','ico',(x.name||'?').charAt(0).toUpperCase());}
  row.appendChild(ic);
  const mid=el('div','name');
  mid.appendChild(document.createTextNode(x.name||'Extension'));
  if(!x.enabled){mid.appendChild(el('div','sub','Disabled'));}
  else if(!x.nativeId){mid.appendChild(el('div','sub','Not loaded yet - open a web page first'));}
  else if(!x.popup&&!x.options){mid.appendChild(el('div','sub','Runs in the background'));}
  row.appendChild(mid);
  if(canPopup&&canOpts){
    const b=el('button','','Options');
    b.title='Open options page in a tab';
    b.onclick=function(ev){ev.stopPropagation();send({action:'options',id:x.id});};
    row.appendChild(b);
  }
  row.onclick=function(){
    if(canPopup){send({action:'popup',id:x.id});}
    else if(canOpts){send({action:'options',id:x.id});}
  };
  list.appendChild(row);
});
document.getElementById('manage').onclick=function(){send({action:'manage'});};
document.addEventListener('keydown',function(e){if(e.key==='Escape'){send({action:'close'});}});
</script></body></html>"#;
