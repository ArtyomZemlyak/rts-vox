"use strict";

function renderer(canvas, initialPalette) {
  const gl = canvas.getContext("webgl2", {antialias: true, alpha: true});
  if (!gl) throw new Error("Для вращения требуется WebGL 2");
  function shader(type, source) {
    const s = gl.createShader(type);
    gl.shaderSource(s, source);
    gl.compileShader(s);
    if (!gl.getShaderParameter(s, gl.COMPILE_STATUS)) throw new Error(gl.getShaderInfoLog(s));
    return s;
  }
  const prog = gl.createProgram();
  gl.attachShader(prog, shader(gl.VERTEX_SHADER, `#version 300 es
    precision highp float;
    precision highp int;
    layout(location=0) in vec3 point;
    layout(location=1) in vec2 material;
    layout(location=2) in vec2 axle;
    uniform mat3 camera;
    uniform mat3 sunlight;
    uniform vec3 target;
    uniform vec2 projection;
    uniform float span;
    uniform vec2 spin;
    uniform int pass;
    out vec3 world;
    out vec3 rest;
    out vec3 shadePt;
    flat out vec2 tag;
    void main() {
      vec3 p = point;
      if (axle.x >= 0.0) p.xy = axle + mat2(spin.x,spin.y,-spin.y,spin.x) * (p.xy-axle);
      if (pass == 2) {
        vec2 corner = vec2(float(gl_VertexID & 1),float(gl_VertexID >> 1)) * 2.0 - 1.0;
        p = vec3(target.x,-.012,target.z) + vec3(corner.x,0.0,corner.y) * span * 2.0;
      }
      world = p;
      rest = point;
      tag = material;
      vec3 d = p - target;
      vec3 light = d * sunlight / span * vec3(1.0,1.0,-.55);
      shadePt = light * .5 + .5;
      vec3 cam = d * camera;
      gl_Position = pass == 0 ? vec4(light,1.0) : vec4(cam.xy*projection,-cam.z/40.0,1.0);
      if (pass == 3) gl_Position.z -= .00023;
    }
  `));
  gl.attachShader(prog, shader(gl.FRAGMENT_SHADER, `#version 300 es
    precision highp float;
    precision highp int;
    precision highp sampler2DShadow;
    in vec3 world;
    in vec3 rest;
    in vec3 shadePt;
    flat in vec2 tag;
    uniform mat3 camera;
    uniform mat3 sunlight;
    uniform vec3 target;
    uniform float span;
    uniform int pass;
    uniform sampler2DShadow sunmap;
    uniform vec4 palette[16];
    uniform float roughness[16];
    out vec4 colour;
    float shadow(float nl) {
      if (min(shadePt.x,shadePt.y)<.005 || max(shadePt.x,shadePt.y)>.995) return 1.;
      vec3 p = shadePt;
      p.z -= .00034 + .00075 * (1.-max(0.,nl));
      float total = 0.;
      for (int i=-1; i<=1; ++i) for (int j=-1; j<=1; ++j)
        total += texture(sunmap, p+vec3(float(i),float(j),0.)/1536.);
      return total/9.;
    }
    void main() {
      if (pass == 0) { colour=vec4(0.); return; }
      vec3 L = sunlight[2], V = camera[2];
      if (pass == 2) {
        vec2 c = (world.xz-target.xz)/span;
        float falloff = 1.-smoothstep(.42,1.43,length(c));
        vec2 g = (world.xz-target.xz);
        vec2 d = abs(fract(g-.5)-.5) / max(fwidth(g),vec2(.0001));
        float lines = 1.-smoothstep(.1,.83,min(d.x,d.y));
        float direct = shadow(.9);
        float contact = exp(-dot(c*vec2(1.45,1.74),c*vec2(1.45,1.74)));
        vec3 base = vec3(.136,.191,.225) + vec3(.076,.11,.14)*lines;
        base *= (.55+direct*.45)*(1.-contact*.51);
        float a = falloff * smoothstep(.01,.17,V.y);
        colour = vec4(base*a, a);
        return;
      }
      if (pass == 3) {
        vec3 hue = tag.y>.0 ? vec3(1.,.33,.16) : tag.x== -1.? vec3(.32,.85,.98) : vec3(1.,.65,.17);
        colour = vec4(hue*.86,.86); return;
      }
      vec3 normal = normalize(cross(dFdx(world), dFdy(world)));
      int k = int(tag.x);
      float dent = max(0., tag.y);
      vec3 albedo = palette[k].rgb;
      float metallic = palette[k].a;
      float rough = roughness[k];
      if (tag.y < 0.) albedo *= vec3(.66,.65,.63);
      float nv = max(.001, dot(V, normal));
      float nl = max(0.,dot(normal,L));
      float key = shadow(nl);
      float rim = max(dot(normal,normalize(vec3(-.6,.68,.88))),0.);
      float hemi = normal.y*.5+.5;
      vec3 fill = mix(vec3(.26,.26,.30),vec3(.70,.80,1.),hemi);
      vec3 spec = mix(vec3(.036), albedo, metallic);
      vec3 H = normalize(V + L);
      float gloss = mix(145.,12.,rough);
      float sun = pow(max(dot(H,normal),.0),gloss);
      vec3 mirror = reflect(-V,normal);
      float softbox = 1.-smoothstep(.045,.28,abs(mirror.y-.59));
      float fresnel = pow(1.-nv,3.);
      vec3 c = albedo*(fill + nl*key*vec3(1.05,.95,.8)+rim*vec3(.20,.29,.45));
      c += spec * (.77*softbox + 1.25*sun*key) * (1.-rough);
      c += vec3(.25,.49,.63)*fresnel*(.09+.34*hemi);
      c += vec3(.24,.43,.57)*pow(rim,4.)*(.08+metallic*.38);
      if (k==12 || k==5) c+=albedo*1.12;
      if (k==11) c+=vec3(.035,.18,.23)*(.2+softbox);
      c=mix(c,vec3(.15,.061,.028),sqrt(dent)*.78);
      c *= .86+.14*smoothstep(.04,1.,world.y);
      c *= 1.-.025*smoothstep(.75,1.,fract(dot(rest,vec3(6.,10.,2.))));
      // Roll off bright paint without making dark rubber disappear.
      c = c/(vec3(.86)+c*.45);
      colour=vec4(pow(c,vec3(.454545)),1.);
    }
  `));
  gl.linkProgram(prog);
  if (!gl.getProgramParameter(prog, gl.LINK_STATUS)) throw new Error(gl.getProgramInfoLog(prog));
  gl.useProgram(prog);
  const u = Object.fromEntries(["pass","target","projection","span","camera","sunlight",
    "spin","palette","roughness","sunmap"].map(k => [k, gl.getUniformLocation(prog,k)]));
  const palette = new Float32Array(16*4), rough = new Float32Array(16);
  function setPalette(finishes) {
    palette.fill(0); rough.fill(.72);
    for (const [k,v] of Object.entries(finishes)) {
      palette.set(v.slice(0,4), Number(k)*4);
      rough[Number(k)] = v[4];
    }
    gl.uniform4fv(u.palette,palette);
    gl.uniform1fv(u.roughness,rough);
  }
  setPalette(initialPalette);
  gl.uniform1i(u.sunmap,0);

  const res = 1536;
  const depth = gl.createTexture();
  gl.bindTexture(gl.TEXTURE_2D,depth);
  gl.texImage2D(gl.TEXTURE_2D,0,gl.DEPTH_COMPONENT24,res,res,0,gl.DEPTH_COMPONENT,gl.UNSIGNED_INT,null);
  for (const k of [gl.TEXTURE_WRAP_S,gl.TEXTURE_WRAP_T]) gl.texParameteri(gl.TEXTURE_2D,k,gl.CLAMP_TO_EDGE);
  for (const k of [gl.TEXTURE_MIN_FILTER,gl.TEXTURE_MAG_FILTER]) gl.texParameteri(gl.TEXTURE_2D,k,gl.LINEAR);
  gl.texParameteri(gl.TEXTURE_2D,gl.TEXTURE_COMPARE_MODE,gl.COMPARE_REF_TO_TEXTURE);
  const fbo = gl.createFramebuffer();
  gl.bindFramebuffer(gl.FRAMEBUFFER,fbo);
  gl.framebufferTexture2D(gl.FRAMEBUFFER,gl.DEPTH_ATTACHMENT,gl.TEXTURE_2D,depth,0);
  gl.drawBuffers([gl.NONE]);
  gl.readBuffer(gl.NONE);
  if (gl.checkFramebufferStatus(gl.FRAMEBUFFER) !== gl.FRAMEBUFFER_COMPLETE) throw new Error("Недоступны текстуры глубины");
  gl.bindFramebuffer(gl.FRAMEBUFFER,null);
  gl.enable(gl.DEPTH_TEST);
  gl.blendFunc(gl.ONE,gl.ONE_MINUS_SRC_ALPHA);
  function matrix(a,e) {
    const c = Math.cos(a),s = Math.sin(a), t = Math.cos(e), v = Math.sin(e);
    return [-c,0,-s, -s*v,t,c*v, s*t,v,-c*t];
  }
  gl.uniformMatrix3fv(u.sunlight,false,matrix(.87,.98));
  function buffer() {
    const vao = gl.createVertexArray(), vbo = gl.createBuffer();
    gl.bindVertexArray(vao);
    gl.bindBuffer(gl.ARRAY_BUFFER,vbo);
    for (const [loc,len,offset] of [[0,3,0],[1,2,12],[2,2,20]]) {
      gl.enableVertexAttribArray(loc);
      gl.vertexAttribPointer(loc,len,gl.FLOAT,false,28,offset);
    }
    let count = 0;
    return {
      upload(values) {
        gl.bindBuffer(gl.ARRAY_BUFFER,vbo);
        gl.bufferData(gl.ARRAY_BUFFER,values,gl.DYNAMIC_DRAW);
        count = values.length/7;
      },
      paint(mode,pass) {
        gl.bindVertexArray(vao);
        gl.uniform1i(u.pass,pass);
        gl.drawArrays(mode,0,count);
      }
    };
  }
  const body = buffer(), grid = buffer();
  let shadowDirty = true, lastSpin = null;
  function upload(mesh) {
    body.upload(mesh.shell); grid.upload(mesh.lines);
    shadowDirty = true;
  }
  function draw(view, focus, wheel, angle) {
    const ratio = Math.min(2,window.devicePixelRatio || 1);
    const w = Math.max(1,Math.floor(canvas.clientWidth*ratio));
    const h = Math.max(1,Math.floor(canvas.clientHeight*ratio));
    if (canvas.width !== w || canvas.height !== h) { canvas.width = w; canvas.height = h; }
    const scale = view.zoom * Math.min(w/(wheel?3.9:11.2),h/(wheel?4.05:9.55));
    gl.uniform2f(u.projection,2*scale/w,2*scale/h);
    gl.uniform3fv(u.target,focus);
    gl.uniform1f(u.span,wheel?2.45:6.8);
    gl.uniformMatrix3fv(u.camera,false,matrix(view.yaw,view.pitch));
    gl.uniform2f(u.spin,Math.cos(angle),Math.sin(angle));
    gl.enable(gl.CULL_FACE);
    if (shadowDirty || lastSpin !== angle) {
      gl.bindTexture(gl.TEXTURE_2D,null);
      gl.bindFramebuffer(gl.FRAMEBUFFER,fbo);
      gl.viewport(0,0,res,res);
      gl.clear(gl.DEPTH_BUFFER_BIT);
      body.paint(gl.TRIANGLES,0);
      gl.bindFramebuffer(gl.FRAMEBUFFER,null);
      gl.bindTexture(gl.TEXTURE_2D,depth);
      shadowDirty = false;
      lastSpin = angle;
    }
    gl.viewport(0,0,w,h);
    gl.clear(gl.COLOR_BUFFER_BIT|gl.DEPTH_BUFFER_BIT);
    body.paint(gl.TRIANGLES,1);
    gl.disable(gl.CULL_FACE);
    gl.enable(gl.BLEND);
    gl.depthMask(false);
    if (view.pitch > 0) {
      gl.bindVertexArray(null);
      gl.uniform1i(u.pass,2);
      gl.drawArrays(gl.TRIANGLE_STRIP,0,4);
    }
    grid.paint(gl.LINES,3);
    gl.depthMask(true);
    gl.disable(gl.BLEND);
    const err = gl.getError();
    if (err !== gl.NO_ERROR) throw new Error("WebGL " + err);
  }
  return {draw,upload,setPalette};
}
