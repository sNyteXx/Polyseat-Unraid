'use strict';
/*
 * The machine as a display: the graphics chip and the processor on one board, drawn with WebGL2.
 *
 * What lights up is data, not decoration.
 *   GPU   70 towers   the RTX 5070 Ti's 70 shader units, height and brightness = load
 *         8 modules   its 8 memory chips, filled up to the memory in use
 *         10 phases   the row at the edge, lit up to the share of the power limit
 *         colour      who owns the GPU right now
 *   CPU   one tower per thread with that thread's own load, standing where the cores are on the die:
 *         two rows of performance cores with two threads each, then the clusters of four efficiency cores
 * Without a load the silicon shows the interference colours of a bare die.
 */
const Chip = (() => {
  // ---------------------------------------------------------------- geometry
  const cells = [], mem = [], phases = [];
  let cores = [];
  for (let c = 0; c < 7; c++) for (let r = 0; r < 10; r++) {
    const x = (c - 3) * 0.7, z = (r - 4.5) * 0.49;
    cells.push({ x, z, hx: 0.29, hz: 0.195, v: 0, e: 0, d: Math.hypot(x, z), s: Math.random() * 99 });
  }
  for (const s of [-1, 1]) for (const o of [-1.12, 1.12]) {
    mem.push({ x: s * 3.72, z: o, hx: 0.56, hz: 0.92, f: 0 });
    mem.push({ x: o, z: s * 3.72, hx: 0.92, hz: 0.56, f: 0 });
  }
  // Filled in reading order around the die, so the level is easy to follow.
  mem.sort((a, b) => Math.atan2(a.z, a.x) - Math.atan2(b.z, b.x));
  for (let i = 0; i < 10; i++) phases.push({ x: -3.6 + i * 0.8, z: 4.86, hx: 0.26, hz: 0.15, f: 0 });

  // The processor sits on a tongue of the same board, in front on the right.
  const CPU = { x: 8.2, z: 2.6, hx: 2.5, hz: 1.62 };
  function layout(n, p) {
    const at = (x, z, hx, hz, top) => ({ x: CPU.x + x, z: CPU.z + z, hx, hz, top, v: 0, e: 0, load: 0 }), out = [];
    if (p > 0 && p < n) {
      const pc = Math.ceil(p / 4), ec = Math.ceil((n - p) / 8), u = 4.62 / (pc * 1.15 + ec), a = u * 1.15, b = u;
      for (let i = 0; i < n; i++) {
        const e = i - p, col = e < 0 ? Math.floor(i / 4) : Math.floor(e / 8), row = (e < 0 ? Math.floor(i / 2) : Math.floor(e / 4)) % 2 ? 0.55 : -0.55;
        if (e < 0) out.push(at(-2.31 + a * (col + 0.5) + (i % 2 ? 1 : -1) * a * 0.235, row, a * 0.205, 0.43, 1.7));
        else out.push(at(-2.31 + a * pc + b * (col + 0.5) + (e % 2 ? 1 : -1) * b * 0.235, row + (e % 4 > 1 ? 0.225 : -0.225), b * 0.195, 0.185, 1.15));
      }
    } else {
      const rows = n > 8 ? 4 : 2, cols = Math.ceil(n / rows), w = 4.62 / cols, d = 2 / rows;
      for (let i = 0; i < n; i++) out.push(at(-2.31 + w * (Math.floor(i / rows) + 0.5), -1 + d * (i % rows + 0.5), w * 0.42, d * 0.42, 1.5));
    }
    return out;
  }

  const F = 10;
  let N = 0, inst = new Float32Array(0);
  const room = () => { N = 3 + cells.length + mem.length + phases.length + cores.length; if (inst.length < N * F) inst = new Float32Array((N + 32) * F); };

  // Four stops each, dark to white hot.
  const hex = h => [1, 3, 5].map(i => Math.pow(parseInt(h.slice(i, i + 2), 16) / 255, 2.2));
  const RAMPS = {
    polyseat: ['#32062e', '#c01f5e', '#ff6a4c', '#fff0d8'].map(hex),
    ki: ['#07123f', '#1f56e8', '#5cb4ff', '#effbff'].map(hex),
    vm: ['#0d2409', '#4d9a1d', '#c8e63c', '#fdffe6'].map(hex),
    frei: ['#111114', '#4a4a52', '#a2a2ab', '#ffffff'].map(hex),
  };
  // The processor belongs to nobody in particular, so its colour never changes.
  const IVORY = ['#15120f', '#6b5f52', '#d9cdb9', '#ffffff'].map(hex);

  // ---------------------------------------------------------------- state
  const st = { load: 0, vram: 0, watt: 0, cpu: 0, owner: 'frei', charge: 0, chargeOwner: 'polyseat', work: 0, dim: 0 };
  const own = { from: 'frei', to: 'frei', t0: -99 };
  const ptr = { x: 0, y: 0, tx: 0, ty: 0 };
  let now = 0;
  const calm = matchMedia('(prefers-reduced-motion: reduce)');
  const clamp = (x, a = 0, b = 1) => Math.min(b, Math.max(a, x));
  const smooth = x => { x = clamp(x); return x * x * (3 - 2 * x); };

  /* load, vram, watt, cpu and every thread run from 0 to 1. */
  function set(patch) {
    if (patch.owner && !RAMPS[patch.owner]) patch.owner = 'frei';
    if (patch.owner && patch.owner !== own.to) { own.from = own.to; own.to = patch.owner; own.t0 = now; }
    if (patch.threads) {
      if (cores.length !== patch.threads.length || cores.p !== patch.p) { cores = layout(patch.threads.length, patch.p); cores.p = patch.p; room(); }
      cores.forEach((c, i) => { c.load = patch.threads[i]; });
    }
    Object.assign(st, patch);
  }

  function step(dt) {
    now += dt;
    const still = calm.matches;
    ptr.x += (ptr.tx - ptr.x) * Math.min(1, dt * 4); ptr.y += (ptr.ty - ptr.y) * Math.min(1, dt * 4);
    const since = now - own.t0, ch = st.charge, spring = (c, goal) => { c.v += ((goal - c.e) * 90 - c.v * 13) * dt; c.e = Math.max(0, c.e + c.v * dt); };
    let k = 0;
    const put = (x, z, hx, hz, y, h, e, kind, m, f) => {
      const o = k++ * F;
      inst[o] = x; inst[o + 1] = z; inst[o + 2] = hx; inst[o + 3] = hz; inst[o + 4] = y; inst[o + 5] = h;
      inst[o + 6] = e; inst[o + 7] = kind; inst[o + 8] = m; inst[o + 9] = f;
    };
    const glow = clamp(st.load + ch * 0.7 + st.work * 0.2), turn = smooth(since / 0.9);
    put(0, 0, 5.2, 5.2, -0.34, 0.34, glow, 2, turn, st.cpu);
    // It reaches into the square: both are painted by place, so the overlap cannot be seen and there is no seam.
    put(7.85, 2.6, 3.35, 2.6, -0.34, 0.34, glow, 2, turn, st.cpu);
    put(CPU.x, CPU.z, CPU.hx, CPU.hz, 0, 0.13, st.cpu, 4, -1, 0);
    const busy = clamp(st.load * 1.6 - 0.2);
    for (const c of cells) {
      const arrive = since - c.d * 0.15, m = smooth(arrive / 0.35);
      const a = still ? 0.5 : 0.5 + 0.5 * Math.sin(now * (0.9 + (c.s % 1) * 1.7) + c.s);
      const b = still ? 0.5 : 0.5 + 0.5 * Math.sin(now * 2.3 - c.d * 1.9 + Math.sin(c.s) * 1.4);
      let goal = Math.pow(st.load, 0.85) * (0.10 + 0.78 * a * a + 0.42 * b);
      if (st.work) goal = Math.max(goal, st.work * (still ? 0.25 : 0.5 * Math.pow(0.5 + 0.5 * Math.sin(now * 3.4 - c.d * 2.1), 3)));
      if (ch > 0) goal = Math.max(goal, ch * ch * (0.35 + 0.5 * (still ? 0.5 : 0.5 + 0.5 * Math.sin(now * 38 + c.s * 7))));
      if (arrive > 0 && arrive < 0.32) goal += 0.9 * (1 - arrive / 0.32) * (own.to === 'frei' ? 0.2 : 1);
      spring(c, goal);
      put(c.x, c.z, c.hx, c.hz, 0.12, 0.05 + c.e * 1.9, c.e, 0, ch > 0 ? 1 : m, busy);
    }
    mem.forEach((q, i) => {
      q.f += (clamp(st.vram * mem.length - i) - q.f) * Math.min(1, dt * 5);
      put(q.x, q.z, q.hx, q.hz, 0, 0.26, q.f, 1, smooth((since - 0.35) / 0.5), q.f);
    });
    phases.forEach((q, i) => {
      q.f += (clamp(st.watt * phases.length - i) - q.f) * Math.min(1, dt * 5);
      put(q.x, q.z, q.hx, q.hz, 0, 0.2, q.f, 3, smooth((since - 0.5) / 0.5), 0);
    });
    const warm = clamp(st.cpu * 1.6 - 0.1);
    for (const c of cores) {
      spring(c, Math.pow(c.load, 0.8));
      put(c.x, c.z, c.hx, c.hz, 0.16, 0.05 + c.e * c.top, c.e, 0, -1, warm);
    }
  }

  // ---------------------------------------------------------------- camera
  const mul = (a, b) => { const o = new Float32Array(16); for (let c = 0; c < 4; c++) for (let r = 0; r < 4; r++) { let s = 0; for (let i = 0; i < 4; i++) s += a[i * 4 + r] * b[c * 4 + i]; o[c * 4 + r] = s; } return o; };
  const DIST = 36, AT = [2.05, 0.3, 0.9];
  function look(view, az, el, fit) {
    const e = [AT[0] + Math.sin(az) * Math.cos(el) * DIST, AT[1] + Math.sin(el) * DIST, AT[2] + Math.cos(az) * Math.cos(el) * DIST];
    const f = AT.map((v, i) => (v - e[i]) / DIST), sl = Math.hypot(f[2], f[0]), s = [-f[2] / sl, 0, f[0] / sl];
    const u = [s[1] * f[2] - s[2] * f[1], s[2] * f[0] - s[0] * f[2], s[0] * f[1] - s[1] * f[0]], dot = (a, b) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    const V = new Float32Array([s[0], u[0], -f[0], 0, s[1], u[1], -f[1], 0, s[2], u[2], -f[2], 0, -dot(s, e), -dot(u, e), dot(f, e), 1]);
    const t = fit.scale, near = 5, far = 90;
    // The two numbers in the third column move the whole picture without changing its perspective.
    const P = new Float32Array([t * view.h / view.w, 0, 0, 0, 0, t, 0, 0, -fit.x, -fit.y, (far + near) / (near - far), -1, 0, 0, 2 * far * near / (near - far), 0]);
    return { vp: mul(P, V), eye: e };
  }
  function project(view, x, y, z, cam = view.cam) {
    const m = cam.vp, w = m[3] * x + m[7] * y + m[11] * z + m[15];
    return [(m[0] * x + m[4] * y + m[8] * z + m[12]) / w * 0.5 * view.w + view.w / 2,
      view.h / 2 - (m[1] * x + m[5] * y + m[9] * z + m[13]) / w * 0.5 * view.h];
  }
  // Every corner the scene can reach, so that it fills the space it gets and no more.
  const HULL = [[-5.2, 0, -5.2], [5.2, 0, -5.2], [-5.2, -0.34, 5.2], [11.2, -0.34, 0], [11.2, -0.34, 5.2], [-2.4, 1.5, -2.4], [2.4, 1.5, -2.4], [CPU.x + 2.3, 1.2, CPU.z - 1]];
  function fitted(view) {
    const [l, t, r, b] = view.pad || [6, 6, 6, 6], el = view.elev || 0.66, one = { scale: 1, x: 0, y: 0 }, cam = look(view, Math.PI / 4, el, one);
    const pts = HULL.map(p => project(view, ...p, cam)), xs = pts.map(p => p[0]), ys = pts.map(p => p[1]);
    const x0 = Math.min(...xs), x1 = Math.max(...xs), y0 = Math.min(...ys), y1 = Math.max(...ys), W = Math.max(40, view.w - l - r), H = Math.max(40, view.h - t - b);
    const scale = Math.min(W / (x1 - x0), H / (y1 - y0)), cx = ((x0 + x1) / 2 - view.w / 2) * scale, cy = ((y0 + y1) / 2 - view.h / 2) * scale;
    return { scale, x: (l + W / 2 - view.w / 2 - cx) / view.w * 2, y: -(t + H / 2 - view.h / 2 - cy) / view.h * 2 };
  }

  // ---------------------------------------------------------------- WebGL
  const VS = `#version 300 es
  layout(location=0) in vec3 p; layout(location=1) in vec3 n; layout(location=2) in vec4 a; layout(location=3) in vec4 b; layout(location=4) in vec2 c;
  uniform mat4 vp; out vec3 w, l, nn; flat out vec4 fb; flat out vec2 fc, hs;
  void main(){ w=vec3(a.x+p.x*a.z,b.x+p.y*b.y,a.y+p.z*a.w); l=p; nn=n; fb=b; fc=c; hs=a.zw; gl_Position=vp*vec4(w,1.); }`;
  const FS = `#version 300 es
  precision highp float; in vec3 w,l,nn; flat in vec4 fb; flat in vec2 fc,hs; out vec4 o;
  uniform vec3 eye,R0[4],R1[4],RC[4]; uniform float t; uniform vec2 tilt; uniform vec4 cpu;
  vec3 rmp(vec3 R[4],float x){ x=clamp(x,0.,1.)*3.; return x<1.?mix(R[0],R[1],x):x<2.?mix(R[1],R[2],x-1.):mix(R[2],R[3],x-2.); }
  vec3 heat(float x,float m){ return m<0.?rmp(RC,x):mix(rmp(R0,x),rmp(R1,x),m); }
  vec3 film(float a){ return .5+.5*cos(6.2831*(a+vec3(0.,.33,.67))); }
  float hash(float n){ return fract(sin(n*127.1)*43758.5453); }
  float box(vec2 p,vec2 c,vec2 h){ vec2 q=abs(p-c)-h; return max(q.x,q.y); }
  float lane(float x){ return smoothstep(.30,.18,abs(fract(x*7.5)-.5)); }
  void main(){
    float e=fb.z, kind=fb.w, m=fc.x; vec3 V=normalize(eye-w), N=normalize(nn), col;
    vec3 K=normalize(vec3(-.55,.9,.25)); float dif=max(dot(N,K),0.), fres=pow(1.-max(dot(N,V),0.),4.);
    float spec=pow(max(dot(N,normalize(K+V)),0.),40.);
    if(kind<.5){
      float band=w.x*.085-w.z*.06+tilt.x*.55+tilt.y*.35+t*.012, dark=exp(-e*5.)*(1.-.9*fc.y);
      if(N.y>.5){
        float cut=1.; if(m>=0.){ vec2 q=abs(fract(l.xz*vec2(1.5,1.)+.5)-.5); cut=smoothstep(.0,.06,min(q.x,q.y)); }
        vec2 r=1.-abs(l.xz); float rim=smoothstep(.0,.16,min(r.x*hs.x,r.y*hs.y)*3.4);
        vec3 si=film(band)*(.16+.34*pow(max(0.,sin(band*7.+w.x*.3)),2.))*mix(.55,1.,cut);
        if(m<0.) si=mix(vec3(dot(si,vec3(.34))),si,.5)*.8;
        col=si*dark*.85+vec3(.012)+spec*.25;
        col+=heat(.30+e*.42,m)*(.10+e)*e*(.55+1.0*rim*cut);
      } else {
        float v=l.y, face=N.x>.5?1.:.62;
        float fl=smoothstep(.34,.5,abs(fract(w.y*7.)-.5));
        col=heat(.08+v*.56*min(1.,.40+e),m)*e*(.07+.95*v*v)*face*mix(.62,1.,fl)+vec3(.006)*face;
        col+=(m<0.?vec3(.4):film(band+.2))*.05*dark*face;
      }
    } else if(kind<1.5){
      bool lx=hs.x>hs.y; float u=lx?l.x*.5+.5:l.z*.5+.5, q=lx?l.z:l.x;
      if(N.y>.5){
        col=vec3(.009,.0085,.010)+dif*.007+spec*.12;
        float sg=smoothstep(.07,.12,abs(fract(u*8.)-.5)*-1.+.5), in_=smoothstep(.70,.62,abs(q))*smoothstep(.0,.03,u-.05)*smoothstep(.0,.03,.95-u);
        float lit=step(u,fc.y*.92+.04);
        col+=in_*sg*(lit*heat(.62,m)*.85+(1.-lit)*vec3(.012));
      } else { col=vec3(.012)+dif*.02+heat(.5,m)*fc.y*.10*l.y; }
    } else if(kind<2.5){
      // One board in the shape of an L: the graphics chip on the square, the processor on the tongue.
      vec2 p=w.xz, a=abs(p); float edge=min(box(p,vec2(0.),vec2(5.2)),box(p,vec2(6.6,2.6),vec2(4.6,2.6)));
      if(N.y<.5&&edge<-.02) discard; // a side that ends inside the other part
      if(N.y>.5){
        float die=box(p,vec2(0.),vec2(2.42)), sock=box(p,cpu.xy,cpu.zw);
        col=vec3(.0062,.0058,.0072)*(1.+.5*dif)+spec*.02;
        // traces between die and memory, with bits running along them
        float along=a.x>a.y?a.x:a.y, side=a.x>a.y?p.y:p.x, id=floor(side*7.5)+(a.x>a.y?40.:0.)+(a.x>a.y?sign(p.x):sign(p.y))*90.;
        float ln=lane(side)*step(2.5,along)*step(along,3.16)*step(abs(side),2.0)*step(.16,abs(side));
        float run=fract(along*1.1*(hash(id)>.5?1.:-1.)-t*(1.1+hash(id+3.)*1.6)+hash(id));
        col+=ln*(vec3(.030)+heat(.62,m)*e*(.12+2.2*pow(run,9.)));
        // The lanes to the processor. What runs on them is not measured, so they stay plain copper.
        col+=lane(p.y)*step(2.27,p.y)*step(p.y,3.07)*step(2.56+max(0.,p.y-2.3),p.x)*step(p.x,cpu.x-cpu.z)*vec3(.052,.036,.022);
        // light the two dies throw onto the board
        col+=heat(.36,m)*e*(.42*exp(-max(die,0.)*2.4)+.035*exp(-max(die,0.)*.6))*step(0.,die);
        col+=heat(.40,-1.)*fc.y*(.20*exp(-max(sock,0.)*3.)+.02*exp(-max(sock,0.)*.8))*step(0.,sock);
        // die seat, edge, pin 1 marker, mounting holes
        col+=vec3(.05)*smoothstep(.03,.0,abs(die-.02))+vec3(.055,.052,.05)*smoothstep(.05,.0,abs(edge+.22));
        vec2 k=p-vec2(-4.55,-4.55); col+=vec3(.55,.36,.13)*step(0.,k.x)*step(0.,k.y)*step(k.x+k.y,.34)*.8;
        float hole=min(min(length(p-vec2(4.45,-4.45)),length(p-vec2(-4.45,4.45))),length(p-vec2(10.62,.58)));
        col=mix(col,vec3(.004),smoothstep(.22,.19,hole)); col+=vec3(.10,.095,.085)*smoothstep(.035,.0,abs(hole-.21));
      } else { float v=l.y; col=vec3(.020,.019,.022)*(.5+v)+vec3(.16,.15,.14)*smoothstep(.90,1.,v)+heat(.4,m)*e*.03*v; }
    } else if(kind<3.5){
      col=vec3(.016,.015,.015)*(.6+dif)+spec*.2;
      if(N.y>.5) col+=heat(.66,m)*e*.95*smoothstep(1.,.55,max(abs(l.x),abs(l.z)));
      else col+=heat(.5,m)*e*.25*l.y;
    } else {
      // the processor's carrier with its row of contacts
      if(N.y>.5){
        vec2 q=w.xz-cpu.xy, r=hs-abs(q); float d=box(q,vec2(0.),vec2(2.36,1.06)), rim=min(r.x,r.y), s=r.x<r.y?q.y:q.x;
        col=vec3(.0105,.0112,.0108)*(1.+.5*dif)+spec*.05;
        col+=vec3(.30,.20,.075)*smoothstep(.09,.12,rim)*smoothstep(.25,.22,rim)*smoothstep(.20,.12,abs(fract(s*5.)-.5))*.55;
        col+=heat(.38,-1.)*e*(.34*exp(-max(d,0.)*3.2)+.03)*step(0.,d);
        col+=vec3(.05)*smoothstep(.03,.0,abs(d-.02));
      } else col=vec3(.020,.021,.020)*(.4+l.y)+vec3(.09)*smoothstep(.85,1.,l.y);
    }
    col+=fres*vec3(.035,.035,.045);
    o=vec4(col,1.);
  }`;
  const QV = `#version 300 es
  out vec2 u; void main(){ vec2 p=vec2((gl_VertexID<<1)&2,gl_VertexID&2); u=p; gl_Position=vec4(p*2.-1.,0.,1.); }`;
  const BLUR = `#version 300 es
  precision highp float; in vec2 u; out vec4 o; uniform sampler2D s; uniform vec2 d; uniform float cut;
  void main(){ vec3 c=vec3(0.); float W=0.; for(int i=-6;i<=6;i++){ float g=exp(-float(i*i)/16.); vec3 q=texture(s,u+d*float(i)).rgb; if(cut>0.) q*=smoothstep(cut,cut*3.5,max(q.r,max(q.g,q.b))); c+=q*g; W+=g; } o=vec4(c/W,1.); }`;
  const OUT = `#version 300 es
  precision highp float; in vec2 u; out vec4 o; uniform sampler2D s,b1,b2; uniform vec3 bg; uniform float seed,dim;
  float n(vec2 p){ return fract(sin(dot(p,vec2(12.9898,78.233))+seed)*43758.5453); }
  void main(){ vec4 c=texture(s,u); vec3 bl=texture(b1,u).rgb*.42+texture(b2,u).rgb*.62;
    vec2 q=min(u,1.-u); bl*=smoothstep(0.,.16,q.x)*smoothstep(0.,.14,q.y)*dim;
    vec3 x=c.rgb*dim+bl; x=1.-exp(-x*1.55); x=pow(x,vec3(1./2.2));
    vec3 base=1.-(1.-bg)*(1.-pow(1.-exp(-bl*1.45),vec3(1./2.2)));
    o=vec4(mix(base,max(x,vec3(0.)),c.a)+(n(gl_FragCoord.xy)-.5)/255.*1.6,1.); }`;

  let gl = null, prog = {}, vao, ibo, held = 0, cv, fmt, cache = {};
  function init() {
    cv = document.createElement('canvas');
    gl = cv.getContext('webgl2', { antialias: false, alpha: false, preserveDrawingBuffer: true, powerPreference: 'low-power' });
    if (!gl) return;
    // Phones take the context away in the background. The page builds it again when it is needed.
    cv.addEventListener('webglcontextlost', e => { e.preventDefault(); gl = null; });
    cv.addEventListener('webglcontextrestored', () => { cv = undefined; cache = {}; held = 0; try { init(); } catch { gl = null; } });
    const hdr = gl.getExtension('EXT_color_buffer_float'); gl.getExtension('OES_texture_float_linear');
    fmt = hdr ? [gl.RGBA16F, gl.RGBA, gl.HALF_FLOAT] : [gl.RGBA8, gl.RGBA, gl.UNSIGNED_BYTE];
    const make = (v, f) => {
      const p = gl.createProgram();
      for (const [type, src] of [[gl.VERTEX_SHADER, v], [gl.FRAGMENT_SHADER, f]]) {
        const s = gl.createShader(type); gl.shaderSource(s, src); gl.compileShader(s);
        if (!gl.getShaderParameter(s, gl.COMPILE_STATUS)) throw new Error(gl.getShaderInfoLog(s));
        gl.attachShader(p, s);
      }
      gl.linkProgram(p);
      if (!gl.getProgramParameter(p, gl.LINK_STATUS)) throw new Error(gl.getProgramInfoLog(p));
      const at = {}; return { p, u: name => at[name] ??= gl.getUniformLocation(p, name) };
    };
    prog = { box: make(VS, FS), blur: make(QV, BLUR), out: make(QV, OUT) };
    const v = [], quad = (n, a, b, c, d) => { for (const q of [a, b, c, a, c, d]) v.push(...q, ...n); };
    quad([0, 1, 0], [-1, 1, 1], [1, 1, 1], [1, 1, -1], [-1, 1, -1]);
    quad([1, 0, 0], [1, 0, 1], [1, 0, -1], [1, 1, -1], [1, 1, 1]); quad([-1, 0, 0], [-1, 0, -1], [-1, 0, 1], [-1, 1, 1], [-1, 1, -1]);
    quad([0, 0, 1], [-1, 0, 1], [1, 0, 1], [1, 1, 1], [-1, 1, 1]); quad([0, 0, -1], [1, 0, -1], [-1, 0, -1], [-1, 1, -1], [1, 1, -1]);
    vao = gl.createVertexArray(); gl.bindVertexArray(vao);
    gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer()); gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(v), gl.STATIC_DRAW);
    gl.enableVertexAttribArray(0); gl.vertexAttribPointer(0, 3, gl.FLOAT, false, 24, 0);
    gl.enableVertexAttribArray(1); gl.vertexAttribPointer(1, 3, gl.FLOAT, false, 24, 12);
    ibo = gl.createBuffer(); gl.bindBuffer(gl.ARRAY_BUFFER, ibo);
    [[2, 4, 0], [3, 4, 16], [4, 2, 32]].forEach(([l, n, o]) => { gl.enableVertexAttribArray(l); gl.vertexAttribPointer(l, n, gl.FLOAT, false, F * 4, o); gl.vertexAttribDivisor(l, 1); });
    gl.bindVertexArray(null);
  }
  function drop(key) { const { made } = cache[key]; made.t.forEach(x => gl.deleteTexture(x)); made.f.forEach(x => gl.deleteFramebuffer(x)); made.r.forEach(x => gl.deleteRenderbuffer(x)); delete cache[key]; }
  function targets(w, h) {
    const key = w + 'x' + h; if (cache[key]) return cache[key];
    const old = Object.keys(cache); if (old.length > 1) drop(old[0]); // resizing must not pile up buffers
    const made = { t: [], f: [], r: [] };
    const tex = (W, H) => {
      const t = gl.createTexture(); gl.bindTexture(gl.TEXTURE_2D, t); gl.texImage2D(gl.TEXTURE_2D, 0, fmt[0], W, H, 0, fmt[1], fmt[2], null);
      for (const [k, v] of [[gl.TEXTURE_MIN_FILTER, gl.LINEAR], [gl.TEXTURE_MAG_FILTER, gl.LINEAR], [gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE], [gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE]]) gl.texParameteri(gl.TEXTURE_2D, k, v);
      const f = gl.createFramebuffer(); gl.bindFramebuffer(gl.FRAMEBUFFER, f); gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, t, 0); made.t.push(t); made.f.push(f);
      return { t, f, W, H };
    };
    const ms = gl.createFramebuffer(); gl.bindFramebuffer(gl.FRAMEBUFFER, ms); made.f.push(ms);
    const n = Math.min(4, gl.getParameter(gl.MAX_SAMPLES));
    [[gl.COLOR_ATTACHMENT0, fmt[0]], [gl.DEPTH_ATTACHMENT, gl.DEPTH_COMPONENT24]].forEach(([at, f]) => { const r = gl.createRenderbuffer(); gl.bindRenderbuffer(gl.RENDERBUFFER, r); gl.renderbufferStorageMultisample(gl.RENDERBUFFER, n, f, w, h); gl.framebufferRenderbuffer(gl.FRAMEBUFFER, at, gl.RENDERBUFFER, r); made.r.push(r); });
    const d = k => [Math.max(1, w / k | 0), Math.max(1, h / k | 0)];
    return cache[key] = { made, ms, full: tex(w, h), a: tex(...d(4)), b: tex(...d(4)), c: tex(...d(10)), d: tex(...d(10)) };
  }
  function drawGL(view, W, H) {
    if (cv.width !== W || cv.height !== H) { cv.width = W; cv.height = H; }
    const T = targets(W, H), c = view.cam;
    gl.bindFramebuffer(gl.FRAMEBUFFER, T.ms); gl.viewport(0, 0, W, H); gl.clearColor(0, 0, 0, 0); gl.enable(gl.DEPTH_TEST); gl.enable(gl.CULL_FACE); gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
    const p = prog.box, charging = st.charge > 0; gl.useProgram(p.p);
    gl.uniformMatrix4fv(p.u('vp'), false, c.vp); gl.uniform3fv(p.u('eye'), c.eye); gl.uniform1f(p.u('t'), calm.matches ? 0 : now); gl.uniform2f(p.u('tilt'), ptr.x, ptr.y);
    gl.uniform4f(p.u('cpu'), CPU.x, CPU.z, CPU.hx, CPU.hz);
    gl.uniform3fv(p.u('R0'), RAMPS[charging ? own.to : own.from].flat()); gl.uniform3fv(p.u('R1'), RAMPS[charging ? st.chargeOwner : own.to].flat()); gl.uniform3fv(p.u('RC'), IVORY.flat());
    gl.bindVertexArray(vao); gl.bindBuffer(gl.ARRAY_BUFFER, ibo);
    if (held !== inst.byteLength) { held = inst.byteLength; gl.bufferData(gl.ARRAY_BUFFER, held, gl.DYNAMIC_DRAW); }
    gl.bufferSubData(gl.ARRAY_BUFFER, 0, inst); gl.drawArraysInstanced(gl.TRIANGLES, 0, 30, N);
    gl.bindFramebuffer(gl.READ_FRAMEBUFFER, T.ms); gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER, T.full.f); gl.blitFramebuffer(0, 0, W, H, 0, 0, W, H, gl.COLOR_BUFFER_BIT, gl.NEAREST);
    gl.disable(gl.DEPTH_TEST); gl.disable(gl.CULL_FACE);
    const q = prog.blur; gl.useProgram(q.p); gl.activeTexture(gl.TEXTURE0); gl.uniform1i(q.u('s'), 0);
    const pass = (src, dst, dx, dy, cut) => { gl.bindFramebuffer(gl.FRAMEBUFFER, dst.f); gl.viewport(0, 0, dst.W, dst.H); gl.bindTexture(gl.TEXTURE_2D, src.t); gl.uniform2f(q.u('d'), dx / dst.W, dy / dst.H); gl.uniform1f(q.u('cut'), cut); gl.drawArrays(gl.TRIANGLES, 0, 3); };
    pass(T.full, T.a, 0.9, 0, 0.22); pass(T.a, T.b, 0, 0.9, 0); pass(T.b, T.c, 1.1, 0, 0); pass(T.c, T.d, 0, 1.1, 0);
    const o = prog.out; gl.useProgram(o.p); gl.bindFramebuffer(gl.FRAMEBUFFER, null); gl.viewport(0, 0, W, H);
    [['s', T.full], ['b1', T.b], ['b2', T.d]].forEach(([n, x], i) => { gl.activeTexture(gl.TEXTURE0 + i); gl.bindTexture(gl.TEXTURE_2D, x.t); gl.uniform1i(o.u(n), i); });
    gl.uniform3fv(o.u('bg'), view.bg); gl.uniform1f(o.u('seed'), now % 7); gl.uniform1f(o.u('dim'), 1 - 0.7 * st.dim); gl.drawArrays(gl.TRIANGLES, 0, 3);
    view.ctx.drawImage(cv, 0, 0);
  }

  // Without WebGL2: the same boxes as flat polygons, back to front.
  function draw2D(view, W, H) {
    const g = view.ctx, k = W / view.w, R = RAMPS[st.charge > 0 ? st.chargeOwner : own.to], fade = 1 - 0.7 * st.dim;
    const css = (c, a = 1) => `rgba(${c.map(v => Math.round(255 * Math.pow(1 - Math.exp(-v * fade * 1.6), 1 / 2.2))).join()},${a})`;
    const mix = (c, f, base = 0.012) => c.map(v => base + v * f), film = a => [0, 0.33, 0.67].map(p => 0.5 + 0.5 * Math.cos(6.2831 * (a + p)));
    const glow = (x, y, z, r, c, a) => { const [px, py] = project(view, x, y, z).map(v => v * k), q = g.createRadialGradient(px, py, 0, px, py, r * k * view.w / 15); q.addColorStop(0, css(c, a)); q.addColorStop(0.4, css(c, a * 0.4)); q.addColorStop(1, css(c, 0)); g.globalCompositeOperation = 'lighter'; g.fillStyle = q; g.fillRect(0, 0, W, H); g.globalCompositeOperation = 'source-over'; };
    const at = (R, x) => { x = clamp(x) * 3; const i = Math.min(2, x | 0), f = x - i; return R[i].map((v, j) => v + (R[i + 1][j] - v) * f); };
    g.fillStyle = `rgb(${view.bg.map(v => v * 255).join()})`; g.fillRect(0, 0, W, H);
    const list = [], depth = b => b[7] === 2 ? -99 : b[7] === 4 ? -50 : b[0] + b[1]; for (let i = 0; i < N; i++) list.push(inst.subarray(i * F, i * F + F));
    list.sort((a, b) => depth(a) - depth(b));
    for (const b of list) {
      const [x, z, hx, hz, y, h, e, kind, m, busy] = b, C = m < 0 ? IVORY : R, P = (a, c, d) => project(view, x + a * hx, y + c * h, z + d * hz).map(v => v * k);
      const poly = (pts, c) => { g.fillStyle = css(c); g.beginPath(); pts.forEach((p, i) => i ? g.lineTo(...p) : g.moveTo(...p)); g.fill(); };
      let top = [0.007, 0.0065, 0.008], side = [0.016, 0.015, 0.017];
      if (kind === 0) {
        const band = x * 0.085 - z * 0.06 + ptr.x * 0.55 + now * 0.012, s = (0.16 + 0.34 * Math.max(0, Math.sin(band * 7 + x * 0.3)) ** 2) * Math.exp(-e * 5) * (1 - 0.9 * busy), hot = at(C, 0.3 + e * 0.42);
        top = film(band).map((v, i) => 0.012 + v * s * 0.8 + hot[i] * (0.1 + e) * e * 1.35); side = mix(at(C, 0.1 + 0.42 * Math.min(1, 0.4 + e)), e * 0.55, 0.006);
      } else if (kind === 1) { top = mix(at(R, 0.62), e * 0.7); side = mix(at(R, 0.5), e * 0.08, 0.014); } else if (kind === 3) { top = mix(at(R, 0.66), e * 0.85); side = mix(at(R, 0.5), e * 0.2, 0.012); } else if (kind === 4) { top = mix(at(C, 0.4), e * 0.06, 0.013); side = [0.02, 0.021, 0.02]; }
      poly([P(1, 0, 1), P(1, 0, -1), P(1, 1, -1), P(1, 1, 1)], side); poly([P(-1, 0, 1), P(1, 0, 1), P(1, 1, 1), P(-1, 1, 1)], side.map(v => v * 0.62)); poly([P(-1, 1, 1), P(1, 1, 1), P(1, 1, -1), P(-1, 1, -1)], top);
      if (kind === 1) for (let i = 1; i < 8; i++) { const u = i / 4 - 1, q = hx > hz; g.strokeStyle = css([0.007, 0.0065, 0.008]); g.lineWidth = Math.max(1, k); g.beginPath(); g.moveTo(...P(q ? u : -1, 1, q ? -1 : u)); g.lineTo(...P(q ? u : 1, 1, q ? 1 : u)); g.stroke(); }
    }
    for (const q of mem) glow(q.x, 0.3, q.z, 2.4, at(R, 0.5), 0.34 * q.f);
    glow(0, 0.6, 0, 6, at(R, 0.5), 0.62 * Math.max(clamp(st.load * 1.6 - 0.2), st.charge)); glow(CPU.x, 0.5, CPU.z, 3.5, at(IVORY, 0.5), 0.4 * st.cpu);
  }

  // ---------------------------------------------------------------- loop
  const views = new Set();
  let last = 0;
  function frame(ts) {
    requestAnimationFrame(frame);
    // A 120 Hz phone does not need 120 pictures of a chip a second, and a quiet chip not even 60.
    const lazy = st.load < 0.04 && st.cpu < 0.2 && !st.charge && !st.work && now - own.t0 > 2;
    if (ts - last < (lazy ? 28 : 12)) return;
    const dt = Math.min(0.05, (ts - last) / 1000 || 0.016); last = ts;
    let drawn = false;
    for (const v of views) {
      if (!v.el.isConnected) { views.delete(v); continue; }
      const w = v.el.clientWidth, h = v.el.clientHeight; if (!w || !h || !v.seen) continue;
      if (!drawn) { step(dt); drawn = true; }
      const k = Math.min(2, window.devicePixelRatio || 1), W = Math.round(w * k), H = Math.round(h * k), pad = v.room ? v.room(w, h) : v.pad, key = [w, h, pad].join();
      if (v.el.width !== W || v.el.height !== H) { v.el.width = W; v.el.height = H; }
      v.w = w; v.h = h; v.pad = pad;
      if (v.key !== key) { v.key = key; v.fit = fitted(v); }
      v.cam = look(v, Math.PI / 4 + (calm.matches ? 0 : Math.sin(now * 0.32) * 0.05) + ptr.x * 0.12, (v.elev || 0.66) + ptr.y * 0.08, v.fit);
      (gl ? drawGL : draw2D)(v, W, H);
      v.after && v.after(v);
    }
  }
  const io = new IntersectionObserver(es => es.forEach(e => { e.target._chip.seen = e.isIntersecting; }));
  /* opt.room(w, h) gives the margins [left, top, right, bottom] that the numbers around the chip need. */
  function mount(el, opt = {}) {
    if (!inst.length) { cores = layout(28, 16); cores.p = 16; room(); }
    if (cv === undefined) { try { init(); } catch (err) { console.warn('chip: falling back to 2D', err.message); gl = null; } requestAnimationFrame(frame); }
    const v = { el, ctx: el.getContext('2d', { alpha: false }), bg: [11 / 255, 10 / 255, 12 / 255], seen: true, ...opt };
    el._chip = v; views.add(v); io.observe(el);
    return v;
  }
  addEventListener('pointermove', e => { ptr.tx = e.clientX / innerWidth * 2 - 1; ptr.ty = e.clientY / innerHeight * 2 - 1; }, { passive: true });
  addEventListener('deviceorientation', e => { if (e.gamma == null) return; ptr.tx = clamp(e.gamma / 35, -1, 1); ptr.ty = clamp((e.beta - 45) / 35, -1, 1); });

  // Runs the motion forward without drawing, so a page opens in a settled state.
  const settle = (sec = 3) => { for (let i = 0; i < sec * 40; i++) step(0.025); };

  return { mount, set, project, settle, state: st, cpu: CPU };
})();
