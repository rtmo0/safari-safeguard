/*! Generated artifact — do not edit. Edit extension-src/site-style.js and run scripts/minify-extension-js.sh */
(()=>{"use strict";const s=typeof browser<"u"?browser:chrome;if(window.top!==window||window.__safeguardSiteStyle)return;window.__safeguardSiteStyle=!0;const r="safeguardSiteStyleV1",a=(location.hostname||"").replace(/^www\./,"");if(!a)return;let e=null;const d=t=>{const n=[];t.dark&&n.push(`
        html { filter: invert(1) hue-rotate(180deg) contrast(0.92) !important; background: #fff !important; }
        img, video, picture, canvas, iframe, embed, object, svg image,
        [style*="background-image"], [style*="background: url"], [style*="background:url"] {
          filter: invert(1) hue-rotate(180deg) !important;
        }
        picture img, [style*="background-image"] img { filter: none !important; }`);const o=Number(t.zoom);return o&&o!==1&&n.push(`html { zoom: ${Math.min(Math.max(o,.5),3)} !important; }`),t.font&&n.push(`
        p, li, dd, dt, td, th, blockquote, figcaption, label, h1, h2, h3, h4, h5, h6, article, input, textarea {
          font-family: -apple-system, system-ui, "Helvetica Neue", sans-serif !important;
        }
        p, li, dd, blockquote { line-height: 1.55 !important; }`),n.join(`
`)},l=t=>{const n=t?d(t):"";if(!n){e?.remove(),e=null;return}e||(e=document.createElement("style"),e.setAttribute("data-safeguard-site-style","")),e.textContent=n;const o=document.head||document.documentElement;o&&(e.parentNode!==o||e!==o.lastElementChild)&&o.appendChild(e)};let i=null;s.storage?.local?.get(r).then(t=>{i=t?.[r]?.[a]||null,l(i)}).catch(()=>{}),s.storage?.onChanged?.addListener((t,n)=>{n!=="local"||!t[r]||(i=t[r].newValue?.[a]||null,l(i))}),document.addEventListener("DOMContentLoaded",
()=>{i&&l(i)})})();
