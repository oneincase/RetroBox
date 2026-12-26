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

const platforms = {
  家用机: ['FC / NES', 'SFC / SNES', 'Nintendo 64', 'GameCube / Wii', 'Wii U',
    'PlayStation', 'PlayStation 2', 'Master System', 'Mega Drive', 'Sega CD',
    '32X', 'Saturn', 'Dreamcast', 'PC Engine', 'PC-FX', 'Atari 2600'],
  掌机: ['GB / GBC', 'Game Boy Advance', 'Nintendo DS', 'Nintendo 3DS',
    'PSP', 'PS Vita', 'Game Gear', 'WonderSwan', 'Neo Geo Pocket'],
  街机: ['Arcade'],
  网页与移动端: ['Adobe Flash', 'Java J2ME']
};

function makeOptions(container, labels, choose) {
  const buttons = labels.map((label, index) => {
    const button = document.createElement('button');
    button.textContent = label;
    button.onclick = () => choose(index);
    container.append(button);
    return button;
  });
  return current => buttons.forEach((button, i) => button.setAttribute('aria-pressed', current === i));
}
const groups = ['全部', ...Object.keys(platforms)];
const markGroup = makeOptions(select('.filters'), groups, index => {
  markGroup(index);
  const names = index ? platforms[groups[index]] : Object.values(platforms).flat();
  select('.platforms').replaceChildren(...names.map(name => {
    const item = document.createElement('li');
    item.textContent = name;
    return item;
  }));
});
select('.filters button').click();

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
  select('dialog span').textContent = (current + 1) + ' / ' + screenshots.length + ' · ' + title;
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

// Render the landscape once per size on a low-resolution pixel grid.
const canvas = select('canvas');
function drawLandscape() {
  const mobile = window.innerWidth <= 900;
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
  const sun = Math.round(w * (mobile ? .55 : .63));
  const radius = mobile ? 21 : 25;
  const sky = ctx.createLinearGradient(0, horizon - 95, 0, horizon);
  ['#5a359900','#9954bd80','#e5679a','#ff9465'].forEach((c,i) => sky.addColorStop(i/3,c));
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
    const color=rand()>.5?'#ff9a9675':'#f295cd68';
    rect(x,y,rand()*38,1,color);
    rect(x+5,y-2,rand()*18,2,color);
    rect(x-6,y+3,rand()*9,1,color);
  }
  const glow=ctx.createRadialGradient(sun,horizon,10,sun,horizon,90);
  glow.addColorStop(0,'#ffb460');glow.addColorStop(1,'#ff634000');
  rect(0,0,w,h,glow);
  for (let y=-radius;y<=radius;y++) {
    const width=Math.round(Math.sqrt(radius**2-y**2));
    if (y>-10 && (y+10)%5===0) continue;
    rect(sun-width,horizon-radius*.52+y,width*2,1,y<-9?'#ffeb9b':y<1?'#ffcc78':'#ffa06b');
  }
  // Successive ridgelines leave a valley for the reflected sunset.
  ['#ad527f','#733f83','#472f70','#302454'].forEach((color,i) => {
    let noise=0;
    for (let x=0;x<w;x++) {
      const distance=Math.abs(x-sun)/w;
      const roughness=Math.sin(x*.061+i*4)*7+Math.sin(x*.145+i)*2;
      noise=.83*noise+rand()*3-1.5;
      const top=horizon-Math.max(0,(distance*115+roughness+noise)*(mobile ? .7 : x<sun ? .62 : 1)-i*9);
      rect(x,top,1,horizon-Math.round(top)+1,color);
      if (i<3 && Math.cos(x*.061+i*4)*(sun-x)<0) rect(x,top,1,rand()*3,'#ff8e9966');
    }
  });
  if (!mobile) {
    for (let i=0;i<68;i++) {
      ctx.globalAlpha = Math.min(.66, i / 40);
      rect(0,horizon-68+i,w*.62,1,shade);
    }
    ctx.globalAlpha = 1;
  }
  rect(0,horizon,w,35,'#472d69');
  for (let i=0;i<350;i++) {
    const y=rand()*28;
    const x=i%3?rand()*w:sun+(rand()-.5)*(55-y);
    rect(x,horizon+y,rand()*11,1,Math.abs(x-sun)<26?'#ffab79ad':'#b579ba66');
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
