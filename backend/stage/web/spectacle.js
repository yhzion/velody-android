// A second set, drawn behind the dancer and the words. The original depth buffer, light and silhouette stay in the same take.
export const SCENERY = `#version 300 es
precision highp float;
uniform vec2 uSize;
uniform vec3 uHero;
uniform vec4 uCue; // world, progress, strength, song seed
uniform float uTime, uDetail;
uniform vec3 uEye;
uniform mat4 uBack;
out vec4 o;
float hash(vec2 p) {
  vec3 q = fract(p.xyx * vec3(.1031,.103,.0973));
  q += dot(q,q.yzx + 33.33);
  return fract((q.x + q.y) * q.z);
}
float noise2(vec2 p) {
  vec2 i = floor(p), u = fract(p); u *= u * (3. - 2. * u);
  return mix(mix(hash(i),hash(i+vec2(1,0)),u.x),mix(hash(i+vec2(0,1)),hash(i+1.),u.x),u.y);
}
float band(float d,float w,float feather) { return 1.-smoothstep(w,w+feather,abs(d)); }
vec3 city(vec2 p, float t, float floorY) {
  float scroll = t * 27. + uCue.w * 47.;
  vec2 s = floor(p * 152.);
  vec2 sun = s - vec2(min(36., uSize.x/uSize.y*31.), 37.);
  float d = length(sun);
  vec3 c = mix(vec3(1.,.45,.42),vec3(.27,.12,.45),smoothstep(-8.,56.,s.y));
  c = mix(c,vec3(.065,.046,.213),smoothstep(43.,95.,s.y));
  c += .26 * vec3(1.,.30,.12) * exp(-d*.05);
  if (d < 21. && (sun.y>0. || mod(s.y,4.) > .8)) c = mix(vec3(1.,.4,.29),vec3(1.,.96,.63),smoothstep(-21.,21.,sun.y));
  vec2 tile = floor(s/13.), f = mod(s,13.);
  float h = hash(tile+uCue.w);
  if (s.y>18. && h>.54 && d>24. && min(abs(f.x-5.),abs(f.y-6.))==0. && max(abs(f.x-5.),abs(f.y-6.))<=step(.89,h)) c += vec3(.8,.71,.39)*(.7+.3*sin(3.*t+50.*h));
  for (int k=0;k<3;k++) {
    float layer = float(k), x = s.x + floor(scroll * (.12+.19*layer));
    float width = 9.+4.*layer, column = floor(x/width);
    float f = hash(vec2(column,layer+uCue.w));
    float y = s.y - floor(17. - layer * 11. - f * 24. + 5.*sin(column));
    float col = mod(x,width);
    if (y < 0. || (col==3. && y<6. && f>.61)) {
      c = mix(vec3(.56,.31,.57), vec3(.095,.075,.27),layer*.5);
      if (y == -1.) c += vec3(.27,.13,.12);
      if (y < -2. && col > 1. && col < width-1. && mod(col,4.) < 2. && mod(-y,5.) < 2. && hash(vec2(floor(x/4.),floor(-y/5.)))>.5) c += mix(vec3(.14,.39,.59),vec3(.95,.52,.16),step(.5,f));
    }
  }
  float ledge = floor(152. * floorY), y = s.y - ledge;
  float x = s.x + floor(scroll);
  if (y <= 0.) {
    vec2 brick = vec2(mod(x+floor(y/6.)*6.,12.),mod(y,6.));
    c = y > -2. ? vec3(.58,1.,.94) : y > -4. ? vec3(.09,.55,.61) : mix(vec3(.08,.06,.22),vec3(.29,.19,.45),.27 + .15*hash(floor(vec2(x/12.,y/6.))));
    if (y < -4. && (brick.x==0. || brick.y==0.)) c *= .45;
    if (y < -4. && brick.y==5.) c += vec3(.08,.04,.19);
  } else if (y < 6. && (mod(x,18.)<1. || y==5.)) c *= .57;
  return c;
}
vec4 arcade(vec2 p, vec2 h, float u) {
  float enter = smoothstep(.02,.23,u), release = smoothstep(.62,.89,u);
  float pix = 1./152.;
  vec2 cell = floor(p / pix);
  float chip = hash(floor(cell/3.)+uCue.w);
  float aspect = uSize.x/uSize.y;
  vec2 edge = abs(p-mix(h,vec2(0),enter)) - mix(vec2(.13,.075), vec2(.52*aspect,.52), enter);
  float gap = max(edge.x,edge.y);
  float gate = 1.-smoothstep(-pix,pix,gap);
  vec2 r = p-h;
  float rip = length(r) - release * (.75 + .47*aspect) + (chip-.5)*(.11*release);
  float burst = smoothstep(.61,.635,u);
  float keep = mix(1.,smoothstep(-.018,.018,rip),burst);
  vec3 c = city(p,uTime,h.y-2.*uHero.z);
  c *= .94+.06*step(.28,fract(gl_FragCoord.y*.5));
  vec2 frame = abs(r)-vec2(2.58,2.)*uHero.z;
  float rim = band(max(frame.x,frame.y),pix*.64,pix*.34);
  c = mix(c,vec3(.42,1.,.89),rim*(1.-release)*.87);
  c += vec3(1.,.85,.54) * (band(gap,.013,.007) + burst*band(rip,.013,.023));
  float a = gate * keep;
  float splinter = step(.73,chip) * band(rip,.10,.045) * burst * (1.-release);
  float opacity = max(a,splinter)*uCue.z;
  return vec4(mix(c,vec3(1.,.81,.37),splinter)*opacity,opacity);
}
vec4 altitude(vec2 p, vec3 ray, float u, bool fall) {
  float plunge = fall ? smoothstep(.48,.81,u)*(1.-smoothstep(.82,.96,u)) : 0.;
  float sun = length(p-vec2(-.32,.22));
  vec3 c = mix(vec3(1.,.76,.56),vec3(.18,.61,.86),smoothstep(-.45,.35,ray.y));
  c += vec3(.18,.14,.05)*exp(-sun*5.);
  vec2 sky = vec2(ray.x+.74*ray.z,ray.y) * vec2(3.,5.) + vec2(.035*uTime,.10*uEye.y);
  float puff = .73*noise2(sky) + .27*noise2(sky*3.1);
  float bank = smoothstep(.44,.7,puff-ray.y*.5);
  vec3 cloud = mix(vec3(.51,.62,.81),vec3(1.,.95,.85),smoothstep(.28,.75,puff));
  c = mix(c,cloud,bank);
  float streak = 0.;
  if (uDetail>.15) {
    vec2 q = fall ? p.yx : p;
    vec2 stripe = vec2(q.x*3. + (fall ? 1.6*uEye.y : -1.85*uTime),q.y*76.);
    float h = hash(floor(stripe));
    streak = step(.86,h) * band(fract(stripe.y)-.5,.019,.08) * (1.-smoothstep(.04,.39,abs(fract(stripe.x)-.5)));
  }
  float mist = fall ? plunge * smoothstep(.51,.8,noise2(p*vec2(4.,9.)+vec2(.17*uTime,uEye.y*.52))) : 0.;
  c = mix(c,vec3(.88,.95,1.),mist);
  float a = uCue.z*(.09+.40*bank+.35*mist);
  return vec4(c*a+streak*uCue.z*(fall ? plunge : .22),a);
}
vec4 below(vec2 p, vec3 ray, float u) {
  float t = uTime;
  float top = smoothstep(-.63,.64,ray.y);
  vec2 q = ray.xz / (abs(ray.y) + .38) * 4. + uEye.xz*.22;
  float crest = noise2(q+t*.14) - noise2(q*1.15-t*.13);
  float net = pow(max(0.,1.-abs(crest)*3.5),3.) * smoothstep(.05,.55,ray.y);
  float x = (p.x-.23)/(1.1-p.y) + sin(t*.31)*.02;
  float shaft = (.46+.27*sin(x*28.+t*.71)+.21*sin(x*61.-t*.37)+.06*sin(x*129.));
  shaft *= shaft * top * exp(-abs(x)*1.8);
  vec3 water = mix(vec3(.015,.085,.25),vec3(.05,.66,.72),top);
  vec3 light = vec3(.46,1.,.95) * (.39*shaft + .25*net);
  float a = uCue.z*(.29+.20*top);
  float wake = (1.-smoothstep(.04,.21,u)) * (1.-smoothstep(.03,.48,length(p - vec2(0.,.18))));
  return vec4(water*a+(light+vec3(.48,1.,.92)*wake)*uCue.z,a);
}
void main() {
  vec2 uv = gl_FragCoord.xy / uSize;
  vec2 p = (gl_FragCoord.xy - .5*uSize)/uSize.y;
  vec2 h = (uHero.xy-.5)*uSize/uSize.y + vec2(0.,2.*uHero.z);
  vec3 ray = normalize((uBack*vec4(uv*2.-1.,1.,1.)).xyz-uEye);
  float u = uCue.y;
  if (uCue.x<1.5) o = arcade(p,h,u);
  else if (uCue.x<3.5) o = altitude(p,ray,u,uCue.x>2.5);
  else o = below(p,ray,u);
}`;

export const WORLDS = { pixel: 1, flight: 2, fall: 3, reef: 4 };

// Two shoals sweep past the organ, turning in canon. A body and tail are one small, depth-tested quad per fish.
export const SHOAL_VERT = `#version 300 es
uniform mat4 uView;
uniform vec3 uAt, uRight, uForward;
uniform float uTime, uProgress;
out vec2 vQ; flat out vec2 vFish;
void main() {
  float i = float(gl_InstanceID), row = floor(i/9.), n = mod(i,9.);
  float f = fract(i*.61803), t = uProgress*5.2 - .25*n + .17*f + row*2.85;
  float side = cos(t), x = sin(t)*(2.9+row*1.3);
  float y = 1.95+row*1.3 + .48*cos(t*1.8) + .71*(f-.5) + .06*sin(3.*uTime+i);
  float d = 2.1 + 1.5*side + row*1.2 + f;
  vec2 q = vec2(gl_VertexID & 1,gl_VertexID >> 1)*2.-1.;
  float size = .23 + .17*f;
  vec3 p = uAt+uRight*(x + q.x*size*(.16+.84*abs(side)))+uForward*d;
  p.y += y + size*(q.y*.5 - .34*q.x*sin(t*1.8));
  vQ = vec2(q.x*sign(side),q.y);
  vFish = vec2(f,sin(uTime*7.5+3.*i));
  gl_Position = uView*vec4(p,1.);
}`;
export const SHOAL_FRAG = `#version 300 es
precision highp float;
uniform float uStrength;
in vec2 vQ; flat in vec2 vFish; out vec4 o;
void main() {
  vec2 p = vQ;
  p.y += .29*vFish.y*smoothstep(.1,.95,-p.x);
  float body = length((p-vec2(.17,0.))*vec2(1.38,1.62));
  float tail = max(-.95-p.x,abs(p.y)*.81+p.x+.39);
  float fin = max(abs(p.x+p.y*.42-.22)*1.65+p.y*.32-.39,p.y-.83);
  float shape = min(min(body-1.,tail),max(-p.y,fin));
  float a = (1.-smoothstep(-.06,.06,shape))*uStrength;
  vec3 c = mix(vec3(1.,.41,.23),vec3(1.,.83,.41),vFish.x);
  c = mix(c,vec3(.42,.99,.92),smoothstep(.57,.7,vFish.x));
  c *= .84+.2*p.y+.23*smoothstep(.34,.5,p.y);
  c += .28*(1.-smoothstep(.035,.09,abs(p.x+.13*p.y-.31)));
  c *= .23+.77*smoothstep(.08,.14,length((p-vec2(.6,.14))*vec2(1.8,1.)));
  o = vec4(c*a,a);
}`;
