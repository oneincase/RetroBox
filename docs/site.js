const select = selector => document.querySelector(selector);
const menu = select('.menu');
function toggleMenu(open) {
  menu.setAttribute('aria-expanded', open);
}
menu.onclick = () => toggleMenu(menu.getAttribute('aria-expanded') !== 'true');
document.addEventListener('click', event => {
  if (!menu.contains(event.target)) toggleMenu(false);
});

document.addEventListener('focusin', event => {
  if (!event.target.closest('#nav, .menu')) toggleMenu(false);
});
window.matchMedia('(max-width: 900px)').addEventListener('change', () => toggleMenu(false));

const root = document.documentElement;
const device = select('.device');
const motion = select('#motion');
const reduced = matchMedia('(prefers-reduced-motion: reduce)');
function setMotion(paused) {
  root.classList.toggle('paused', paused);
  motion.title = paused ? '开启动效' : '暂停动效';
  motion.setAttribute('aria-label', motion.title);
  motion.querySelector('path').setAttribute('d', paused ? 'M6 3v18l15-9z' : 'M5 4h5v16H5zm9 0h5v16h-5z');
  device.style.removeProperty('--tilt');
  device.style.removeProperty('--turn');
}
setMotion(reduced.matches);
reduced.addEventListener('change', e => setMotion(e.matches));
motion.onclick = () => setMotion(!root.classList.contains('paused'));
select('#night').onclick = event => {
  const night = root.classList.toggle('night');
  event.currentTarget.setAttribute('aria-pressed',night);
  event.currentTarget.title = night ? '切回黄昏' : '切换月夜';
  drawLandscape();
};
device.addEventListener('pointermove', event => {
  if (event.pointerType !== 'mouse' || root.classList.contains('paused')) return;
  const box = device.getBoundingClientRect();
  device.style.setProperty('--tilt', (0.5 - (event.clientY-box.top)/box.height)*13 + 'deg');
  device.style.setProperty('--turn', ((event.clientX-box.left)/box.width - 0.5)*15 + 'deg');
});
device.onpointerleave = () => {
  device.style.removeProperty('--tilt');
  device.style.removeProperty('--turn');
};

const platforms = {
  家用机: [
    ['FC / NES','FCEUmm','红白机'], ['SFC / SNES','Snes9x','超任'],
    ['Nintendo 64','Mupen64Plus-Next','N64'], ['GameCube / Wii','Dolphin','GC NGC'],
    ['Wii U','Cemu','NUS Loadiine WUA'], ['PlayStation','PCSX-ReARMed','PS1 PSX'],
    ['PlayStation 2','PCSX2','PS2'], ['Master System','Genesis Plus GX','SMS'],
    ['Mega Drive','Genesis Plus GX','MD'], ['Sega CD','Genesis Plus GX','MCD'],
    ['32X','PicoDrive'], ['Saturn','Beetle Saturn','土星 SS'], ['Dreamcast','ParaLLEl DC','DC'],
    ['PC Engine','Beetle PCE'], ['PC-FX','Beetle PC-FX'], ['Atari 2600','Stella 2014']
  ],
  掌机: [
    ['GB / GBC','Gambatte','Game Boy'], ['Game Boy Advance','mGBA'],
    ['Nintendo DS','melonDS','NDS'], ['Nintendo 3DS','Citra'], ['PSP','PPSSPP'],
    ['PS Vita','Vita3K','PSV VPK'], ['Game Gear','Genesis Plus GX','GG'],
    ['WonderSwan','Beetle WonderSwan','WS'], ['Neo Geo Pocket','Beetle NeoPop','NGP']
  ],
  街机: [['Arcade','FBNeo / MAME 2003-Plus','街机']],
  网页与移动端: [['Adobe Flash','Ruffle','SWF Flash'], ['Java J2ME','FreeJ2ME','JAR Java J2ME Android']]
};

function makeOptions(container, labels, choose) {
  const buttons = labels.map((label,index) => {
    const button = document.createElement('button');
    button.textContent = label;
    button.onclick = () => choose(index);
    container.append(button);
    return button;
  });
  return current => buttons.forEach((button,i) => button.setAttribute('aria-pressed',current === i));
}

const groups = ['全部', ...Object.keys(platforms)];
const search = select('.search input');
const tiles = [];
// Pixel silhouettes for a console, handheld, arcade cabinet and monitor.
const icons = [
  'M2 5h20v14H2z M5 8v3h14V8z M5 14v2h3v-2z M16 14v2h3v-2z',
  'M5 1h14v19h-3v2H5z M8 4v7h8V4z M8 14v2h2v-2z M14 16v2h2v-2z',
  'M5 1h14v5h-1v6h3v3h-2v7H5v-7H3v-3h3V6H5z M8 6v5h8V6z M7 13v2h3v-2z M14 13v2h3v-2z',
  'M2 3h20v15h-8v2h4v2H6v-2h4v-2H2z M5 6v9h14V6z'
];
for (const [group,entries] of Object.entries(platforms)) {
  const category = groups.indexOf(group);
  for (const [name,core,aliases=''] of entries) {
    const item = document.createElement('li');
    item.className = 'type-' + category;
    item.innerHTML = '<svg aria-hidden="true" viewBox="0 0 24 24"><path fill-rule="evenodd" d="' +
      icons[category-1] + '"/></svg><strong></strong><small></small>';
    item.querySelector('strong').textContent = name;
    item.querySelector('small').textContent = core;
    tiles.push({item,category,keywords:[name,core,aliases,group].join(' ').toLowerCase()});
  }
}
let activeGroup = 0;
function filter(index) {
  activeGroup = index;
  markGroup(index);
  const query = search.value.trim().toLowerCase();
  const results = tiles.filter(t => (!index || t.category === index) && t.keywords.includes(query));
  select('.platforms').replaceChildren(...results.map(({item},i) => {
    item.style.setProperty('--delay', Math.min(i,12)*22 + 'ms');
    return item;
  }));
  select('.search output').textContent = results.length + ' / ' + tiles.length;
  select('.empty').hidden = results.length > 0;
}
const markGroup = makeOptions(select('.filters'),groups,filter);
search.oninput = () => filter(activeGroup);
select('.empty button').onclick = () => {
  search.value = '';
  filter(0);
  search.focus();
};
filter(0);

const screenshots = [
  ['home', '首页'], ['library', '游戏库'], ['detail-saves', '存档详情'],
  ['playing-hud', '游玩控制条'], ['gfx-shaders', '画面与滤镜'], ['core-options', '核心选项'],
  ['controller-gamepad', '手柄映射'], ['controller-keyboard', '键盘映射'], ['settings-cores-bios', '核心与 BIOS']
];
const dialog = select('dialog');
const markShot = makeOptions(select('.choices'), screenshots.map(item => item[1]), showShot);
let current = 0;
function showShot(index) {
  current = (index + screenshots.length) % screenshots.length;
  const [file, title] = screenshots[current];
  markShot(current);
  document.querySelectorAll('[data-zoom] img, dialog img').forEach(img => {
    img.src = 'screenshots/' + file + '.png';
    img.alt = 'RetroBox ' + title;
  });
  const label = (current+1) + ' / ' + screenshots.length + ' · ' + title;
  select('.caption').textContent = select('dialog span').textContent = label;
  if (!root.classList.contains('paused')) {
    document.querySelectorAll('.screen img, .viewer img').forEach(img =>
      img.animate([{opacity:.55,transform:'scale(.985)'},{opacity:1,transform:'none'}],{duration:240}));
  }
}
showShot(0);
document.querySelectorAll('[data-step]').forEach(button => {
  button.onclick = () => showShot(current + Number(button.dataset.step));
});
document.querySelectorAll('[data-zoom]').forEach(button => {
  button.onclick = event => {
    event.preventDefault();
    dialog.showModal();
  };
});
select('dialog [autofocus]').onclick = () => dialog.close();
dialog.onclick = event => {
  if (event.target === dialog) dialog.close();
};
document.addEventListener('keydown', event => {
  if (event.key === 'Escape' && menu.getAttribute('aria-expanded') === 'true') {
    toggleMenu(false);
    menu.focus();
  }
  if (!dialog.open) return;
  if (event.key === 'ArrowLeft') showShot(current - 1);
  if (event.key === 'ArrowRight') showShot(current + 1);
});

let feedbackTimer;
function notify(label) {
  const badge = select('.feedback');
  badge.textContent = label;
  clearTimeout(feedbackTimer);
  feedbackTimer = setTimeout(() => { badge.textContent = ''; }, 1300);
}

let effect = 0;
const modes = ['原图','CRT','LCD'];
function setEffect(index) {
  effect = index;
  root.dataset.effect = modes[index];
  markEffect(index);
}
const markEffect = makeOptions(select('.effects'), modes, setEffect);
setEffect(0);
select('.keys button:first-child').onclick = () => {
  setEffect((effect+1)%modes.length);
  notify(modes[effect]);
};
const colors = ['奶油白','薄荷绿','星云紫','蜜桃粉'];
let color = 0;
select('.keys button:nth-child(2)').onclick = () => {
  color = (color+1)%colors.length;
  device.dataset.color = color;
  notify(colors[color]);
};
for (const button of document.querySelectorAll('[data-key]')) {
  button.onclick = () => select(button.dataset.key === 'x' ? '.keys button:first-child' : '.keys button:nth-child(2)').click();
}
document.addEventListener('keydown', event => {
  if (dialog.open || event.altKey || event.metaKey || event.ctrlKey ||
      event.target.closest('input,textarea,select,[contenteditable]')) return;
  const visible = el => {
    const r = el.getBoundingClientRect();
    return r.top < innerHeight && r.bottom > 0;
  };
  const hero = visible(device);
  if (!hero && !visible(select('.viewer'))) return;
  if (['ArrowLeft','ArrowRight'].includes(event.key)) {
    event.preventDefault();
    showShot(current + (event.key === 'ArrowLeft' ? -1 : 1));
  }
  const key = event.key.toLowerCase();
  if (hero && !event.repeat && ['x','y'].includes(key)) {
    select('.keys button:nth-child(' + (key==='x'?1:2) + ')').click();
  }
});
for (const surface of document.querySelectorAll('.screen, .viewer [data-zoom], dialog figure')) {
  let origin;
  surface.addEventListener('touchstart', e => {
    origin = e.touches.length === 1 ? e.touches[0] : null;
  }, {passive:true});
  surface.addEventListener('touchend', e => {
    if (!origin) return;
    const dx = e.changedTouches[0].clientX - origin.clientX;
    const dy = e.changedTouches[0].clientY - origin.clientY;
    origin = null;
    if (Math.abs(dx) > Math.max(40, Math.abs(dy)*1.4)) {
      if (e.cancelable) e.preventDefault();
      showShot(current + (dx<0 ? 1 : -1));
    }
  }, {passive:false});
}

const enter = new IntersectionObserver(entries => {
  for (const {target,isIntersecting} of entries) {
    if (!isIntersecting) continue;
    target.classList.add('arrived');
    enter.unobserve(target);
  }
});
document.querySelectorAll('.block h2, .gallery, #features article, .downloads li').forEach(el => enter.observe(el));
const lake = select('.lake');
for (let i=0; i<24; i++) {
  const glint = document.createElement('i');
  const y = i*17%22;
  glint.style.cssText = 'bottom:calc(var(--water) - ' + y + 'px);left:' + (Math.sin(i*5)*(56-y)) +
    'px;width:' + (4+i%9*2) + 'px;height:2px;animation-delay:' + (-i*.38) + 's';
  lake.append(glint);
}
const sky = select('.sky');
for (let i=0;i<44;i++) {
  const star = document.createElement('b');
  star.style.left = (i*37%100)+'%';
  star.style.top = (i*53%83)+'%';
  star.style.animationDelay = -(i%11)*.45+'s';
  sky.append(star);
}
new IntersectionObserver(([entry]) => {
  select('#home').classList.toggle('offscreen', !entry.isIntersecting);
}).observe(select('#home'));

// Render the landscape once per size on a low-resolution pixel grid.
const canvas = select('canvas');
function drawLandscape() {
  const mobile = window.innerWidth <= 900;
  const night = root.classList.contains('night');
  const scale = mobile ? 2 : 3;
  const w = canvas.width = Math.round(canvas.clientWidth / scale);
  const h = canvas.height = Math.round(canvas.clientHeight / scale);
  const ctx = canvas.getContext('2d');
  let seed = 937;
  const rand = () => (seed = seed * 16807 % 2147483647) / 2147483647;
  function rect(x, y, width, height, color) {
    ctx.fillStyle = color;
    ctx.fillRect(Math.round(x), Math.round(y), Math.round(width), Math.round(height));
  }
  const horizon = h - (mobile ? 22 : 26);
  const sun = Math.round(w * (mobile ? .55 : .76));
  const radius = mobile ? 22 : 28;
  const sky = ctx.createLinearGradient(0, horizon - 95, 0, horizon);
  const skyColors = night ? ['#21307400','#31359688','#2476a1','#74dddc'] :
    ['#5a359900','#9954bd80','#e5679a','#ff9465'];
  skyColors.forEach((c,i) => sky.addColorStop(i/3,c));
  rect(0,0,w,h,sky);
  const shade = ctx.createLinearGradient(0,0,w*.62,0);
  shade.addColorStop(0,'#101433ed');
  shade.addColorStop(.63,'#17173dae');
  shade.addColorStop(1,'#16144200');
  if (!mobile) rect(0,0,w,h,shade);
  for (let i=0;i<w*h/420;i++) {
    const x=rand()*w, y=rand()*(horizon-36);
    if (mobile ? y<165 : x<w*.4 && x>w*.06 && y<145) continue;
    rect(x,y,1,1,rand()>.85?'#ffe2bd':'#d7c6ff65');
  }
  for (const [x,y] of (mobile ? [[.1,.21],[.9,.15],[.22,.49],[.94,.68]] :
    [[.045,.34],[.37,.24],[.48,.15],[.92,.2],[.425,.62],[.965,.54],[.54,.72]])) {
    rect(x*w-1,y*h,3,1,'#ffbe84');
    rect(x*w,y*h-2,1,5,'#ffbe84');
    rect(x*w,y*h,1,1,'#fff');
  }
  for (let i=0;i<60;i++) {
    const x=rand()*w, y=horizon-10-rand()*63;
    if (!mobile && x<w*.42 && y<horizon-35) continue;
    const color=night ? (rand()>.5?'#80a3ff47':'#75f0f430') : (rand()>.5?'#ff9a9675':'#f295cd68');
    rect(x,y,rand()*38,1,color);
    rect(x+5,y-2,rand()*18,2,color);
    rect(x-6,y+3,rand()*9,1,color);
  }
  const glow=ctx.createRadialGradient(sun,horizon,10,sun,horizon,90);
  glow.addColorStop(0,night?'#b2edff':'#ffb460');
  glow.addColorStop(1,night?'#5178ef00':'#ff634000');
  rect(0,0,w,h,glow);
  for (let y=-radius;y<=radius;y++) {
    const width=Math.round(Math.sqrt(radius**2-y**2));
    if (!night && y>-10 && (y+10)%5===0) continue;
    const light = night ? (y<-9?'#f0fcff':y<1?'#d0eeff':'#b7deff') :
      (y<-9?'#ffeb9b':y<1?'#ffcc78':'#ffa06b');
    rect(sun-width,horizon-radius*.52+y,width*2,1,light);
  }
  // Successive ridgelines leave a valley for the reflected sunset.
  if (night) {
    for (const [x,y,r] of [[-10,-18,4],[-5,-10,2],[10,-16,3],[6,-24,2]]) {
      rect(sun+x,horizon+y-r,r*2,r*2,'#86b9e04a');
    }
  }
  const ridges = night ? ['#4879af','#304c95','#273474','#1b2350'] :
    ['#ad527f','#733f83','#472f70','#302454'];
  ridges.forEach((color,i) => {
    let noise=0;
    for (let x=0;x<w;x++) {
      const distance=Math.abs(x-sun)/w;
      const roughness=Math.sin(x*.061+i*4)*7+Math.sin(x*.145+i)*2;
      noise=.83*noise+rand()*3-1.5;
      const top=horizon-Math.max(0,(distance*115+roughness+noise)*(mobile ? .7 : x<sun ? .62 : 1)-i*9);
      rect(x,top,1,horizon-Math.round(top)+1,color);
      if (i<3 && Math.cos(x*.061+i*4)*(sun-x)<0) rect(x,top,1,rand()*3,night?'#80feff55':'#ff8e9966');
    }
  });
  if (!mobile) {
    for (let i=0;i<68;i++) {
      ctx.globalAlpha = Math.min(.66, i / 40);
      rect(0,horizon-68+i,w*.62,1,shade);
    }
    ctx.globalAlpha = 1;
  }
  rect(0,horizon,w,35,night?'#193364':'#472d69');
  for (let i=0;i<350;i++) {
    const y=rand()*28;
    const x=i%3?rand()*w:sun+(rand()-.5)*(55-y);
    rect(x,horizon+y,rand()*11,1,Math.abs(x-sun)<26?(night?'#a6f6ffb0':'#ffab79ad'):(night?'#719aff66':'#b579ba66'));
  }
  function pine(x,y,size,color) {
    rect(x,y-size,1,size,color);
    for(let k=2;k<size;k++) {
      const r=Math.floor(k*.23*(.55+(k%5)/8));
      rect(x-r,y-size+k,2*r+1,1,color);
    }
  }
  ['#241f4a','#141735','#0b0e20'].forEach((color,i)=>{
    for(let x=0;x<w;x++) {
      const edge=Math.abs(x-sun)/Math.max(sun,w-sun);
      const y=horizon+14+i*9-edge*edge*(28-i*5)+4*Math.sin(x*.033+i*2);
      rect(x,y,1,h,color);
      if (y<horizon+11+i*9 && rand()<.39) pine(x,y,Math.floor((6+rand()*21)*edge),color);
    }
    for(const x of [0,w-1]) pine(x,h-2,42+12*i,color);
  });
  const fade=ctx.createLinearGradient(0,h-12,0,h);
  fade.addColorStop(0,'#0b0e2000');fade.addColorStop(1,'#0b0e20');
  rect(0,h-12,w,12,fade);
}
new ResizeObserver(drawLandscape).observe(canvas);
