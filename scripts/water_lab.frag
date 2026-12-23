#version 300 es
precision highp float;
uniform sampler2D shore;
uniform sampler2D waves;
uniform highp sampler2DArray gravel;
uniform highp sampler2DArray normals;
uniform sampler2D sky;
uniform vec2 size;
uniform vec2 offset;
uniform vec2 span;
uniform float angle;
uniform float time;
uniform float deepest;
uniform int mode;
in vec2 uv;
out vec4 frag;

float sat(float x){return clamp(x,0.,1.);}
float unsigned16(vec2 rg){return dot(rg,vec2(65280.,255.));}
float land(vec2 q){return (unsigned16(texture(shore,q).ba)-32768.)*.01;}
float heightAt(vec2 q){return (unsigned16(texture(waves,q).rg)-32768.)/65536.;}
float wet(vec2 q){return texture(shore,q).g;}

vec3 skyColor(vec3 d,vec3 sun){
    // Use the range hemisphere with the same solar azimuth convention.
    float azimuth=atan(d.x*sun.z-d.z*sun.x,dot(d.xz,sun.xz));
    float elevation=asin(sat(d.y));
    float key=asin(sun.y);
    float latitude=elevation<key?.660*elevation/key:.660+.9107963*(elevation-key)/(1.5707963-key);
    vec2 sampleAt=vec2(fract(.59949+azimuth*.15915494),clamp(1.-latitude*.63661977,.002,.998));
    vec2 hd=textureLod(sky,sampleAt,0.).rg;
    float blue=clamp((.505-hd.g)*4.5,-.23,1.);
    vec3 dome=vec3(1.-blue*.69,1.-blue*.12,1.+blue*1.33)*exp2(hd.r*6.-4.);
    return vec3(.12,.19,.235)+dome*.46;
}

vec3 gradient(float x,vec3 lo,vec3 mid,vec3 hi){
    return mix(mix(lo,mid,sat(x*2.)),hi,sat(x*2.-1.));
}
vec3 display(vec3 x){
    x=max(x,vec3(0));
    return pow(x/(.77+x),vec3(.45455));
}

void main(){
    vec2 p=offset+uv*span;
    vec2 q=p/size;
    vec2 dx=vec2(1./size.x,0.),dz=vec2(0.,1./size.y);
    vec4 field=texture(shore,q);
    vec4 dynamicField=texture(waves,q);
    float wave=heightAt(q);
    float depth=field.r*25.5;
    float y=land(q);
    float inside=smoothstep(.35,.65,field.g);
    float foam=dynamicField.b;
    float stain=dynamicField.a;
    vec3 soil=vec3(.185,.2,.17)+.09*(sat(y)+.13*sin(62.83*y));
    vec3 line=vec3(.75,.85,.82);
    vec3 result;
    if(mode==1){
        // Linear colour up to +/- 12 mm. Label the clipped extremes.
        result=gradient(.5+wave/.024,vec3(.23,.63,1.),vec3(.06,.14,.18),vec3(1.,.75,.28));
        result=mix(soil,result,inside);
    }else if(mode==2){
        float t=depth/deepest;
        float stripes=abs(fract(t*5.+.5)-.5);
        result=gradient(t,vec3(.76,.9,.77),vec3(.12,.57,.60),vec3(.03,.14,.28));
        result=mix(result,line,.42*(1.-smoothstep(.005,.035,stripes)));
        result=mix(soil,result,inside);
    }else if(mode==3){
        vec3 bank=mix(soil,vec3(1.,.66,.25),sqrt(stain));
        result=mix(bank,mix(vec3(.05,.17,.23),vec3(.84,.99,1.),sqrt(foam)),inside);
    }else{
        vec3 sun=normalize(vec3(sin(angle),.78,-cos(angle)));
        vec3 light=vec3(1.,.90,.74);
        vec3 view=normalize(vec3(.22*(uv.x-.5),.85,.94+.15*(.5-uv.y)));

        // Use the closest wet height at the shore rather than interpolating
        // a slope towards an artificial zero in dry cells.
        float hx=(heightAt(q+dx)-wave)*wet(q+dx)+(wave-heightAt(q-dx))*wet(q-dx);
        float hz=(heightAt(q+dz)-wave)*wet(q+dz)+(wave-heightAt(q-dz))*wet(q-dz);
        vec2 waterGradient=5.*vec2(hx,hz);
        // Centimetric wind ripples are optical detail, never a source term.
        vec2 ripples=vec2(.31,.95)*sin(dot(p,vec2(.9,2.4))+4.2*time)
                    +vec2(.88,-.47)*sin(dot(p,vec2(1.54,-.74))+2.7*time)
                    +vec2(.04,-1.)*sin(dot(p,vec2(.39,-3.91))+5.1*time);
        vec2 grain=texture(normals,vec3(p*.010+vec2(time*.013,0.),0.)).rg-.5;
        vec2 details=(ripples*.008+grain*.08)*smoothstep(0.,.31,depth);
        vec3 n=normalize(vec3(-waterGradient.x+details.x,1.,-waterGradient.y+details.y));
        vec3 reflection=reflect(-view,n);
        float d=max(0.,depth+wave);
        vec3 through=refract(-view,n,.7502);
        vec2 bed=p+through.xz*min(d,.65)*6.5*inside;
        vec2 base=bed*.038;
        vec2 drift=texture(normals,vec3(base*.23,0.)).rg-.5;
        vec2 stone=base+.052*drift;
        vec2 sand=mat2(.8,.6,-.6,.8)*base*.68;
        vec2 grass=base*.83+drift*.019;
        vec4 rockSample=texture(gravel,vec3(stone,0.));
        vec4 sandSample=texture(gravel,vec3(sand,1.));
        vec4 grassSample=texture(gravel,vec3(grass,2.));
        float macro=textureLod(gravel,vec3(base*.28+vec2(.58,.14),1.),3.).a;
        float pools=textureLod(gravel,vec3(base*.44,2.),4.).a;
        float influence=(rockSample.a-sandSample.a)*.28+macro*.57+.52*pools;
        float stones=smoothstep(.43,.64,influence+.052-.39*max(y,-.16));
        float stems=smoothstep(.25,.49,y+macro*.29-pools*.21+grassSample.a*.15-.093);
        vec4 albedo=mix(mix(sandSample,rockSample,stones),grassSample,stems);
        vec2 rockXY=2.*texture(normals,vec3(stone,0.)).rg-1.;
        vec2 sandXY=2.*texture(normals,vec3(sand,1.)).rg-1.;
        vec2 grassXY=2.*texture(normals,vec3(grass,2.)).rg-1.;
        vec3 rgb=pow(max(albedo.rgb,vec3(.001)),vec3(2.2));
        vec2 ns=mix(mix(mat2(.8,-.6,.6,.8)*sandXY,rockXY,stones),grassXY,stems);
        rgb*=mix(vec3(1.),vec3(.59,.86,.54),stems);
        vec2 bedGradient=vec2(land(q+dx)-land(q-dx),land(q+dz)-land(q-dz))*5.;
        vec3 bedN=normalize(vec3(ns.x-bedGradient.x,1.,-ns.y-bedGradient.y));
        float shade=1.;
        float above=max(y,0.);
        for(int i=1;i<=8;i++){
            float r=float(i)*(.66+float(i)*.25);
            float horizon=land(q+sun.xz*r/size)-above-.1*r*sun.y;
            shade=min(shade,1.-smoothstep(-.05,.11,horizon));
        }
        float basinShade=sat(1.+.8*(y-(land(q+4.*dx)+land(q-4.*dx)+land(q+4.*dz)+land(q-4.*dz))*.25));
        float solar=max(0.,dot(bedN,sun));
        vec3 direct=2.44*light*solar*shade;
        vec3 indirect=vec3(.28,.365,.54)*(.48+.52*bedN.y);
        vec3 rock=rgb*(.46+macro*.92)*(.78+.36*albedo.a)*(.53+.47*basinShade);
        float damp=max(stain,1.-smoothstep(-.06,.20,y+.062*(albedo.a-.5)));
        float glint=pow(sat(dot(normalize(view+sun),bedN)),96.);
        vec3 dry=rock*(indirect+direct)*(1.-damp*.49)+glint*shade*damp*.115;
        // Two paths, to the bed from the light and back to the eye.
        vec3 trans=exp(-vec3(1.63,.67,.42)*d*2.29);
        vec3 bedLit=rock*.73*(indirect+direct);
        vec3 inScatter=vec3(.012,.066,.081)*(.31+.69*shade);
        vec3 water=mix(inScatter,bedLit,trans);
        float fres=.0204+.9796*pow(1.-sat(dot(view,n)),5.);
        float spec=pow(sat(dot(sun,reflection)),820.);
        vec3 dome=skyColor(reflection,sun);
        water=mix(water,dome,fres)+5.5*spec*light*shade;
        float bubbles=foam*smoothstep(.17,.61,albedo.a+drift.x*.18);
        water=mix(water,vec3(.71,.81,.78)*(.53+.47*shade),sat(bubbles*1.36));
        result=display(mix(dry,water,inside));
        result*=1.-.19*dot(uv-.5,uv-.5);
    }
    frag=vec4(result,1.);
}
