#import <AppKit/AppKit.h>
#import <AVFoundation/AVFoundation.h>
#import <CoreAudio/CoreAudio.h>
#import <CoreAudio/AudioHardwareTapping.h>
#import <CoreAudio/CATapDescription.h>
#import <AudioToolbox/AudioHardwareService.h>
#import <ServiceManagement/ServiceManagement.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <math.h>

#define GLOBAL kAudioObjectPropertyScopeGlobal
#define SYS kAudioObjectSystemObject
#define MAIN kAudioObjectPropertyElementMain
static AudioObjectPropertyAddress addr(UInt32 sel, UInt32 scope, UInt32 element) { return (AudioObjectPropertyAddress){sel,scope,element}; }
static UInt32 scope(bool input) { return input ? kAudioDevicePropertyScopeInput : kAudioDevicePropertyScopeOutput; }
static OSStatus get(UInt32 id, AudioObjectPropertyAddress a, void *b, UInt32 s) { return AudioObjectGetPropertyData(id,&a,0,NULL,&s,b); }
static OSStatus put(UInt32 id, AudioObjectPropertyAddress a, const void *b, UInt32 s) { return AudioObjectSetPropertyData(id,&a,0,NULL,s,b); }
static BOOL writable(UInt32 id, AudioObjectPropertyAddress a) { Boolean v = false; return AudioObjectIsPropertySettable(id,&a,&v) == 0 && v; }
static UInt32 integer(UInt32 id, UInt32 sel) { UInt32 v = 0; get(id,addr(sel,GLOBAL,MAIN),&v,sizeof(v)); return v; }
static bool can_default(UInt32 id,bool input) {
    UInt32 eligible=0;
    return get(id,addr(kAudioDevicePropertyDeviceCanBeDefaultDevice,scope(input),MAIN),&eligible,sizeof(eligible))==0 && eligible;
}
static double nominal_rate(UInt32 id) {
    Float64 rate=0;
    if(get(id,addr(kAudioDevicePropertyNominalSampleRate,GLOBAL,MAIN),&rate,sizeof(rate))||!isfinite(rate)||rate<=0) return 48000;
    return rate;
}
static _Atomic(uint32_t) deviceGeneration;
static dispatch_queue_t deviceQueue;
static AudioObjectPropertyListenerBlock deviceListener;
typedef void (*SoundWake)(void);
static SoundWake uiWake;
static const UInt32 deviceProperties[]={kAudioHardwarePropertyDevices,kAudioHardwarePropertyDefaultInputDevice,kAudioHardwarePropertyDefaultOutputDevice};
static bool deviceWatching[sizeof(deviceProperties)/sizeof(*deviceProperties)];
void sound_watch_devices(bool start, SoundWake wake) {
    uiWake = start ? wake : NULL;
    if(start && !deviceListener) {
        deviceQueue=dispatch_queue_create("local.craft.audio-priority.devices",DISPATCH_QUEUE_SERIAL);
        deviceListener = ^(UInt32 count, const AudioObjectPropertyAddress *properties) {
            atomic_fetch_add_explicit(&deviceGeneration, 1, memory_order_relaxed);
            if (wake) wake();
        };
    }
    if(!deviceListener)return;
    for(size_t i=0;i<sizeof(deviceProperties)/sizeof(*deviceProperties);i++) {
        AudioObjectPropertyAddress a=addr(deviceProperties[i],GLOBAL,MAIN);
        if(start&&!deviceWatching[i]) deviceWatching[i]=AudioObjectAddPropertyListenerBlock(SYS,&a,deviceQueue,deviceListener)==0;
        if(!start&&deviceWatching[i]&&AudioObjectRemovePropertyListenerBlock(SYS,&a,deviceQueue,deviceListener)==0) deviceWatching[i]=false;
    }
}
uint32_t sound_device_generation(void) { return atomic_load_explicit(&deviceGeneration,memory_order_relaxed); }
static id object(UInt32 id, UInt32 sel) { CFTypeRef v = NULL; if(get(id,addr(sel,GLOBAL,MAIN),&v,sizeof(v))) return nil; return CFBridgingRelease(v); }
static OSStatus set_object(AudioObjectID device, AudioObjectPropertySelector selector, id objectValue) {
    CFTypeRef value = (__bridge CFTypeRef)objectValue;
    return put(device, addr(selector, GLOBAL, MAIN), &value, sizeof(value));
}
static NSArray<NSNumber *> *ids(UInt32 id, UInt32 sel, UInt32 sc) {
    AudioObjectPropertyAddress a=addr(sel,sc,MAIN); UInt32 n=0;
    if(AudioObjectGetPropertyDataSize(id,&a,0,NULL,&n)||!n||n>262144) return @[];
    NSMutableData *d=[NSMutableData dataWithLength:n];
    if(AudioObjectGetPropertyData(id,&a,0,NULL,&n,d.mutableBytes)) return @[];
    NSMutableArray *out=[NSMutableArray array]; const UInt32 *p=d.bytes;
    for(UInt32 i=0;i<n/sizeof(*p);i++) if(p[i]) [out addObject:@(p[i])];
    return out;
}
static char *json(id obj) { NSData *d=[NSJSONSerialization dataWithJSONObject:obj options:0 error:nil]; if(!d)return NULL; return strndup(d.bytes,d.length); }
void sound_free(char *p) { free(p); }
uint32_t sound_default(bool input) { return integer(SYS,input?kAudioHardwarePropertyDefaultInputDevice:kAudioHardwarePropertyDefaultOutputDevice); }
static NSString *uid(UInt32 id) { return object(id,kAudioDevicePropertyDeviceUID); }
static UInt32 channel_count(UInt32 id, bool input) {
    UInt32 sc=scope(input), size=0; AudioObjectPropertyAddress a=addr(kAudioDevicePropertyStreamConfiguration,sc,MAIN);
    const size_t header = offsetof(AudioBufferList, mBuffers);
    if(AudioObjectGetPropertyDataSize(id,&a,0,NULL,&size)||size<header||size>262144) return 0;
    NSMutableData *d=[NSMutableData dataWithLength:size];
    if(AudioObjectGetPropertyData(id,&a,0,NULL,&size,d.mutableBytes)||size<header||size>d.length) return 0;
    AudioBufferList *buf=d.mutableBytes; if (buf->mNumberBuffers>(size-header)/sizeof(AudioBuffer)) return 0;
    UInt32 n=0; for(UInt32 i=0;i<buf->mNumberBuffers;i++) n+=buf->mBuffers[i].mNumberChannels;
    return n;
}
static NSArray<NSValue *> *controls(UInt32 id, bool input, bool mute) {
    UInt32 sc=scope(input); UInt32 sel=mute?kAudioDevicePropertyMute:kAudioDevicePropertyVolumeScalar;
    AudioObjectPropertyAddress a=addr(sel,sc,MAIN);
    if(!mute){a.mSelector=kAudioHardwareServiceDeviceProperty_VirtualMainVolume; if(writable(id,a)) return @[[NSValue valueWithBytes:&a objCType:@encode(AudioObjectPropertyAddress)]]; a.mSelector=sel;}
    if(writable(id,a)) return @[[NSValue valueWithBytes:&a objCType:@encode(AudioObjectPropertyAddress)]];
    NSMutableArray *out=[NSMutableArray array];
    UInt32 total = MIN(channel_count(id, input), 256);
    for (UInt32 channel = 1; channel <= total; ++channel) {
        a.mElement = channel;
        if (writable(id, a)) [out addObject:[NSValue valueWithBytes:&a objCType:@encode(AudioObjectPropertyAddress)]];
    }
    return out;
}
static id level(UInt32 id,bool input,bool mute) {
    float sum=0; int n=0;
    for(NSValue *v in controls(id,input,mute)) { AudioObjectPropertyAddress a; [v getValue:&a size:sizeof(a)];
        if(mute){UInt32 bit=0;if(!get(id,a,&bit,sizeof(bit))){sum+=bit!=0;n++;}}
        else {float x=0;if(!get(id,a,&x,sizeof(x)) && isfinite(x)){sum+=x;n++;}}
    }
    if (!n) return NSNull.null;
    if (mute) return [NSNumber numberWithBool:sum == n];
    return @(sum / n);
}
char *sound_devices(void) { @autoreleasepool {
    NSMutableArray *result=[NSMutableArray array];
    for(NSNumber *key in ids(SYS,kAudioHardwarePropertyDevices,GLOBAL)){
        UInt32 id_=key.unsignedIntValue; UInt32 alive=1;
        get(id_,addr(kAudioDevicePropertyDeviceIsAlive,GLOBAL,MAIN),&alive,sizeof(alive));

        if(!alive) continue;
        NSString *u=uid(id_); if(!u||[u hasPrefix:@"local.craft.audio-priority.tap."])continue;
        BOOL in_=can_default(id_,true),out=can_default(id_,false); if(!in_&&!out)continue;
        NSArray *members=object(id_,kAudioAggregateDevicePropertyFullSubDeviceList) ?: @[];
        [result addObject:@{@"id":key,@"uid":u,@"name":object(id_,kAudioObjectPropertyName)?:u,
          @"input":[NSNumber numberWithBool:in_],@"output":[NSNumber numberWithBool:out],@"in_level":in_?level(id_,YES,NO):NSNull.null,@"out_level":out?level(id_,NO,NO):NSNull.null,
          @"in_mute":in_?level(id_,YES,YES):NSNull.null,@"out_mute":out?level(id_,NO,YES):NSNull.null,
          @"transport":@(integer(id_,kAudioDevicePropertyTransportType)),@"rate":@(nominal_rate(id_)),@"members":members}];
    } return json(result);
} }
int sound_select(UInt32 dev,bool input) {
    if(!dev) return -50;
    UInt32 prop = input?kAudioHardwarePropertyDefaultInputDevice:kAudioHardwarePropertyDefaultOutputDevice;
    return put(SYS,addr(prop,GLOBAL,MAIN),&dev,sizeof(dev));
}
int sound_control(UInt32 id,bool input,bool mute,float x) { @autoreleasepool {
    OSStatus r=kAudioHardwareUnknownPropertyError; int succeeded=0;
    x=fminf(1,fmaxf(0,x));
    for(NSValue *v in controls(id,input,mute)) {
        AudioObjectPropertyAddress a; [v getValue:&a size:sizeof(a)];
        UInt32 bit=x>=0.5f;
        r=mute?put(id,a,&bit,sizeof(bit)):put(id,a,&x,sizeof(x)); if(!r) succeeded++;
    }return succeeded?0:r;
} }
static NSArray *subdevices(NSArray<NSString *> *members) {
    NSMutableArray *result=[NSMutableArray array]; for(NSString *u in members) [result addObject:@{@"uid":u}]; return result;
}
static NSArray<NSString *> *parse_members(const char *text) {
    if(!text)return nil;
    id a=[NSJSONSerialization JSONObjectWithData:[NSData dataWithBytes:text length:strlen(text)] options:0 error:nil];
    if(![a isKindOfClass:NSArray.class]||![a count]) return nil;
    for(id item in a) if(![item isKindOfClass:NSString.class]||![item length])return nil;
    return a;
}
static bool owned_uid(NSString *u) { return [u hasPrefix:@"local.craft.audio-priority.multi."]; }
static OSStatus find_device(NSString *u, AudioObjectID *device) {
    CFStringRef uidValue = (__bridge CFStringRef)u;
    *device = kAudioObjectUnknown;
    UInt32 size = sizeof(*device);
    AudioObjectPropertyAddress property = addr(kAudioHardwarePropertyTranslateUIDToDevice, GLOBAL, MAIN);
    return AudioObjectGetPropertyData(SYS, &property, sizeof(uidValue), &uidValue, &size, device);
}
static NSMutableDictionary *group_config(NSString *name,NSString *u,NSArray *members,bool input) {
    NSMutableDictionary *d=[@{@"uid":u,@"name":name,@"subdevices":subdevices(members),@"master":members[0],@"private":@NO} mutableCopy];
    if(!input)d[@"stacked"]=@1;
    return d;
}
int sound_group_test(void) { @autoreleasepool {
    NSDictionary *output=group_config(@"Pair",@"test",@[@"one",@"two"],false);
    NSDictionary *input=group_config(@"Single",@"test",@[@"one"],true);
    if(![output[@"stacked"] isEqual:@1]||input[@"stacked"]||![output[@"master"] isEqual:@"one"]||[output[@"private"] boolValue])return 1;
    if(![output[@"subdevices"] isEqual:@[@{@"uid":@"one"},@{@"uid":@"two"}]])return 2;
    if(parse_members("[]")||parse_members("[\"one\"]").count!=1)return 3;
    return 0;
} }
char *sound_group_uid(void) { @autoreleasepool {
    return strdup([@"local.craft.audio-priority.multi." stringByAppendingString:NSUUID.UUID.UUIDString].UTF8String);
} }
int sound_multi_configure(const char *group,const char *label,const char *arr,bool input,bool update,UInt32 *out) { @autoreleasepool {
    NSArray *m=parse_members(arr); if(!m||!out||!label||!group) return -50;
    NSString *u=[NSString stringWithUTF8String:group]; if(!owned_uid(u))return -50;
    NSString *name=[NSString stringWithUTF8String:label]; if(!name.length) return -50;
    OSStatus status = find_device(u, out);
    if (status) return status;
    if (*out == kAudioObjectUnknown) {
        NSDictionary *config = group_config(name, u, m, input);
        return AudioHardwareCreateAggregateDevice((__bridge CFDictionaryRef)config, out);
    }
    if (!update) return noErr;
    AudioObjectID device = *out;
    if (![u isEqualToString:uid(device)]) return kAudioHardwareBadDeviceError;

    NSString *previousName = object(device, kAudioObjectPropertyName);
    NSArray *previousMembers = object(device, kAudioAggregateDevicePropertyFullSubDeviceList);
    NSString *previousMaster = object(device, kAudioAggregateDevicePropertyMainSubDevice);
    if (!previousName || !previousMembers) return kAudioHardwareBadDeviceError;

    bool membersChanged = ![m isEqualToArray:previousMembers];
    if (membersChanged) {
        status = set_object(device, kAudioAggregateDevicePropertyFullSubDeviceList, m);
        if (status) return status;
        if (![m.firstObject isEqualToString:object(device, kAudioAggregateDevicePropertyMainSubDevice)]) {
            status = set_object(device, kAudioAggregateDevicePropertyMainSubDevice, m.firstObject);
        }
    }
    if (!status && ![name isEqualToString:previousName]) {
        status = set_object(device, kAudioObjectPropertyName, name);
    }
    if (status && membersChanged) {
        set_object(device, kAudioAggregateDevicePropertyFullSubDeviceList, previousMembers);
        if (previousMaster.length) set_object(device, kAudioAggregateDevicePropertyMainSubDevice, previousMaster);
    }
    return status;
} }
int sound_multi_remove(const char *group){ @autoreleasepool {
    if (!group) return -50;
    NSString *u = [NSString stringWithUTF8String:group];
    if (!owned_uid(u)) return -50;
    AudioObjectID device;
    OSStatus status = find_device(u, &device);
    if (status) return status;
    if (device == kAudioObjectUnknown) return noErr;
    if (![u isEqualToString:uid(device)]) return kAudioHardwareBadDeviceError;
    return AudioHardwareDestroyAggregateDevice(device);
} }

typedef struct { float gain, limiter, step, release; UInt32 channels; } Dsp;
@interface APRRenderState : NSObject {
@public
    _Atomic(float) gain;
    Dsp dsp;
}
@end
@implementation APRRenderState
@end

@interface APRStream : NSObject {
@public
    UInt32 tap, device, destination;
    AudioDeviceIOProcID proc;
}
@property(nonatomic,strong) APRRenderState *renderState;
@property(nonatomic,copy) NSArray *processes;
@property(nonatomic,copy) NSString *destinationUID;
@property(nonatomic) double destinationRate;
@end
@implementation APRStream
- (void)dealloc {
    if(proc){AudioDeviceStop(device,proc);AudioDeviceDestroyIOProcID(device,proc);}
    if(device) AudioHardwareDestroyAggregateDevice(device);
    if(tap) { if(@available(macOS 14.2,*)) AudioHardwareDestroyProcessTap(tap); }
}
@end
static NSMutableDictionary<NSString *,APRStream *> *streams;
static NSMutableDictionary<NSString *,NSDictionary *> *rows;
bool sound_mix_supported(void) { if(@available(macOS 14.4,*))return true; return false; }
static NSRunningApplication *application(pid_t pid, NSString *bid, NSArray<NSRunningApplication *> *living) {
    NSRunningApplication *app=[NSRunningApplication runningApplicationWithProcessIdentifier:pid];
    if(app.activationPolicy==NSApplicationActivationPolicyRegular&&app.bundleIdentifier) return app;
    if(bid){
        NSRunningApplication *best=nil;
        for(NSRunningApplication *candidate in living){
            NSString *key=candidate.bundleIdentifier;
            if(!key.length||candidate.activationPolicy!=NSApplicationActivationPolicyRegular)continue;
            if([bid isEqual:key]||[bid hasPrefix:[key stringByAppendingString:@"."]])
                if(!best||key.length>best.bundleIdentifier.length)best=candidate;
        }
        if(best)return best;
    }
    return app;
}
char *sound_mix_snapshot(void) { @autoreleasepool {
    if(!sound_mix_supported())return json(@[]);
    NSMutableDictionary<NSString *,NSMutableDictionary *> *next=[NSMutableDictionary dictionary];
    NSMutableDictionary<NSNumber *,NSNumber *> *usableOutputs = [NSMutableDictionary dictionary];
    NSArray<NSRunningApplication *> *living = NSWorkspace.sharedWorkspace.runningApplications;
    for(NSNumber *obj in ids(SYS,kAudioHardwarePropertyProcessObjectList,GLOBAL)){
        UInt32 ident=obj.unsignedIntValue;
        pid_t pid=(pid_t)integer(ident,kAudioProcessPropertyPID);
        if(pid<=0||pid==getpid())continue;
        NSArray *devices=ids(ident,kAudioProcessPropertyDevices,kAudioObjectPropertyScopeOutput);
        if(devices.count==0) devices=ids(ident,kAudioProcessPropertyDevices,GLOBAL);
        NSMutableArray *outputs=[NSMutableArray array];
        for (NSNumber *dev in devices) {
            NSNumber *usable = usableOutputs[dev];
            if (!usable) {
                UInt32 device = dev.unsignedIntValue;
                usable = @(channel_count(device, false) != 0 && ![uid(device) hasPrefix:@"local.craft.audio-priority.tap."]);
                usableOutputs[dev] = usable;
            }
            if (usable.boolValue) [outputs addObject:dev];
        }
        BOOL playing=integer(ident,kAudioProcessPropertyIsRunningOutput)!=0;
        NSString *bid=object(ident,kAudioProcessPropertyBundleID);
        NSRunningApplication *app=application(pid,bid,living);
        if(!playing&&outputs.count==0&&(!app.localizedName||app.activationPolicy==NSApplicationActivationPolicyProhibited))continue;
        NSString *key=app.bundleIdentifier?:bid?:[NSString stringWithFormat:@"pid:%d",pid];
        NSString *name=app.localizedName?:bid?:[NSString stringWithFormat:@"Процесс %d",pid];
        NSMutableDictionary *row=next[key];
        if(!row){row=[@{@"key":key,@"name":name,@"playing":@NO,@"outputs":[NSMutableArray array],@"processes":[NSMutableArray array]} mutableCopy];next[key]=row;}
        [row[@"processes"] addObject:obj];
        if(playing)row[@"playing"]=@YES;
        for(NSNumber *dev in outputs)if(![row[@"outputs"] containsObject:dev])[row[@"outputs"] addObject:dev];
    }
    rows=[NSMutableDictionary dictionary];
    for(NSString *k in next){
        NSMutableDictionary *r=next[k]; r[@"processes"]=[r[@"processes"] sortedArrayUsingSelector:@selector(compare:)];
        r[@"outputs"]=[r[@"outputs"] sortedArrayUsingSelector:@selector(compare:)]; rows[k]=[r copy];
    }
    for(NSString *k in streams.allKeys)if(!rows[k])[streams removeObjectForKey:k];
    NSArray *list=[rows.allValues sortedArrayUsingComparator:^NSComparisonResult(NSDictionary *a,NSDictionary *b){return [a[@"name"] localizedCaseInsensitiveCompare:b[@"name"]];}];
    return json(list);
} }
static bool float_stream(AudioStreamBasicDescription fmt) { return fmt.mFormatID==kAudioFormatLinearPCM && (fmt.mFormatFlags&kAudioFormatFlagIsFloat) && !(fmt.mFormatFlags&kAudioFormatFlagIsBigEndian) && fmt.mBitsPerChannel==32 && fmt.mChannelsPerFrame>0; }
static UInt32 source_channels(NSArray<NSNumber *> *outputs) {
    UInt32 smallest=0;
    for(NSNumber *o in outputs) {
        NSNumber *stream=ids(o.unsignedIntValue,kAudioDevicePropertyStreams,kAudioDevicePropertyScopeOutput).firstObject;
        if(!stream)continue;
        AudioStreamBasicDescription fmt={0};
        if(!get(stream.unsignedIntValue,addr(kAudioStreamPropertyVirtualFormat,GLOBAL,MAIN),&fmt,sizeof(fmt))&&fmt.mChannelsPerFrame)
            smallest=smallest?MIN(smallest,fmt.mChannelsPerFrame):fmt.mChannelsPerFrame;
    }
    return smallest;
}
static float mix_gain(float userGain,bool mute,UInt32 minChannels) {
    return mute?0:fminf(2,fmaxf(0,userGain))*fminf(16,fmaxf(1,(float)minChannels/2));
}
static Dsp dsp_init(double rate, UInt32 channels, float initialGain) {
    return (Dsp){initialGain,1,1.f/(.01f*(float)rate),expf(-1.f/(.12f*(float)rate)),channels};
}
static inline void process_pair(Dsp *dsp, float target, float *left, float *right) {
    float a = *left, b = *right;
    if (!isfinite(a) || !isfinite(b)) a = b = 0;
    dsp->gain += fminf(dsp->step, fmaxf(-dsp->step, target - dsp->gain));
    a *= dsp->gain;
    b *= dsp->gain;
    float peak = fmaxf(fabsf(a), fabsf(b));
    float needed = peak > 0.98f ? 0.98f / peak : 1;
    dsp->limiter = fminf(needed, 1 + (dsp->limiter - 1) * dsp->release);
    *left = a * dsp->limiter;
    *right = b * dsp->limiter;
}
static void render(Dsp *dsp, float target, const AudioBufferList *in, AudioBufferList *out) {
    if(!out) return;
    UInt32 frames=UINT32_MAX, total=0;
    for(UInt32 i=0;i<out->mNumberBuffers;i++){
        AudioBuffer o=out->mBuffers[i]; total+=o.mNumberChannels;
        if(!o.mData)continue;
        memset(o.mData,0,o.mDataByteSize);
        if(o.mNumberChannels){UInt32 n=o.mDataByteSize/sizeof(float)/o.mNumberChannels;if(n<frames)frames=n;}
    }
    if(!in||!total||frames==UINT32_MAX)return;
    // The tap is after any physical input streams in the aggregate.
    UInt32 first=in->mNumberBuffers, inputs=0;
    while(first && inputs<dsp->channels) inputs+=in->mBuffers[--first].mNumberChannels;
    if(inputs!=dsp->channels || !inputs) return;
    AudioBuffer l=in->mBuffers[first], r=l;
    if(inputs==2&&l.mNumberChannels==1)r=in->mBuffers[first+1];
    if(!l.mData||!r.mData||!l.mNumberChannels||!r.mNumberChannels)return;
    UInt32 n=l.mDataByteSize/sizeof(float)/l.mNumberChannels;
    UInt32 nr=r.mDataByteSize/sizeof(float)/r.mNumberChannels;
    frames=MIN(frames,MIN(n,nr));
    const float *left=l.mData,*right=r.mData;
    if (out->mNumberBuffers == 1 && total == 2 && out->mBuffers[0].mData) {
        float *dest = out->mBuffers[0].mData;
        for (UInt32 f = 0; f < frames; ++f) {
            float a = left[f * l.mNumberChannels];
            float b = right[f * r.mNumberChannels + (r.mNumberChannels == 2)];
            process_pair(dsp, target, &a, &b);
            dest[f * 2] = a;
            dest[f * 2 + 1] = b;
        }
        return;
    }
    for(UInt32 f=0;f<frames;f++){
        float a=left[f*l.mNumberChannels], b=right[f*r.mNumberChannels+(r.mNumberChannels==2)];
        process_pair(dsp, target, &a, &b);
        UInt32 channel=0;
        for(UInt32 i=0;i<out->mNumberBuffers;i++){
            AudioBuffer o=out->mBuffers[i];float *dest=o.mData;
            for(UInt32 c=0;c<o.mNumberChannels;c++,channel++){
                if(dest)dest[f*o.mNumberChannels+c]=inputs==1?a:total==1?(a+b)*.5f:(channel&1)?b:a;
            }
        }
    }
}
int sound_mix_apply(const char *key,UInt32 target,float gain,bool mute) { @autoreleasepool {
    if(@available(macOS 14.4,*)){
        NSString *k=[NSString stringWithUTF8String:key]; NSDictionary *row=rows[k];
        NSArray *p=row[@"processes"]; if(!p.count||!target)return -50;
        gain=mix_gain(gain,mute,source_channels(row[@"outputs"]));
        NSString *u=uid(target);if(!u.length)return -50;
        double rate=nominal_rate(target);
        APRStream *old=streams[k];
        if(old && old->destination==target && [old.destinationUID isEqualToString:u] && old.destinationRate==rate && [old.processes isEqualToArray:p]) { atomic_store_explicit(&old.renderState->gain,gain,memory_order_relaxed);return 0; }
        [streams removeObjectForKey:k]; old=nil;
        APRStream *s=[APRStream new];s.processes=p;s->destination=target;s.destinationUID=u;s.destinationRate=rate;
        CATapDescription *desc=[[CATapDescription alloc] initStereoMixdownOfProcesses:p];
        desc.name=@"Микшер приложений"; desc.privateTap=YES; desc.muteBehavior=CATapMutedWhenTapped;
        OSStatus e=AudioHardwareCreateProcessTap(desc,&s->tap);if(e)return e;
        AudioStreamBasicDescription fmt={0}; e=get(s->tap,addr(kAudioTapPropertyFormat,GLOBAL,MAIN),&fmt,sizeof(fmt));
        if(e||!float_stream(fmt)||fmt.mChannelsPerFrame>2||!isfinite(fmt.mSampleRate)||fmt.mSampleRate<=0)return e?:kAudioDeviceUnsupportedFormatError;
        NSDictionary *config=@{@"name":@"Микшер приложений",@"uid":[@"local.craft.audio-priority.tap." stringByAppendingString:NSUUID.UUID.UUIDString],@"private":@YES,@"stacked":@NO,@"master":u,@"subdevices":@[@{@"uid":u}],@"tapautostart":@NO,@"taps":@[@{@"uid":desc.UUID.UUIDString,@"drift":@YES}]};
        e=AudioHardwareCreateAggregateDevice((__bridge CFDictionaryRef)config,&s->device); if(e)return e;
        NSArray *outputStreams=ids(s->device,kAudioDevicePropertyStreams,kAudioDevicePropertyScopeOutput); if(!outputStreams.count)return kAudioDeviceUnsupportedFormatError;
        for(NSNumber *o in outputStreams){AudioStreamBasicDescription f={0}; e=get(o.unsignedIntValue,addr(kAudioStreamPropertyVirtualFormat,GLOBAL,MAIN),&f,sizeof(f));if(e||!float_stream(f))return e?:kAudioDeviceUnsupportedFormatError;}
        APRRenderState *state = [APRRenderState new];
        atomic_init(&state->gain, gain);
        state->dsp = dsp_init(nominal_rate(s->device), fmt.mChannelsPerFrame, gain);
        s.renderState = state;
        // The IO block owns the DSP state even if CoreAudio is still unwinding a stop.
        e = AudioDeviceCreateIOProcIDWithBlock(&s->proc, s->device, NULL,
            ^(const AudioTimeStamp *now, const AudioBufferList *in, const AudioTimeStamp *inputTime,
              AudioBufferList *out, const AudioTimeStamp *outputTime) {
                render(&state->dsp, atomic_load_explicit(&state->gain, memory_order_relaxed), in, out);
            });
        if(e)return e; e=AudioDeviceStart(s->device,s->proc); if(e)return e;
        if(!streams)streams=[NSMutableDictionary dictionary]; streams[k]=s; return 0;
    }return -50;
} }
int sound_dsp_test(void) {
    float in[]={1.f,-.5f,1.f,-.5f,NAN,1.f}, out[6]={0};
    AudioBufferList src={1,{{2,sizeof(in),in}}}, dst={1,{{2,sizeof(out),out}}};
    Dsp s=dsp_init(100,2,1);
    render(&s,2,&src,&dst);
    if(fabsf(out[0]-.98f)>1.e-6f || fabsf(out[1]+.49f)>1.e-6f || out[4]!=0 || out[5]!=0)return 1;
    s=dsp_init(48000,2,0);render(&s,0,&src,&dst);
    for (size_t i = 0; i < sizeof(out) / sizeof(*out); i++) if (out[i] != 0) return 2;
    float stereo[]={.2f,.4f}, mono[]={0};
    AudioBufferList inOne={1,{{2,sizeof(stereo),stereo}}}, outOne={1,{{1,sizeof(mono),mono}}};
    s=dsp_init(48000,2,1);render(&s,1,&inOne,&outOne);
    if(fabsf(mono[0]-.3f)>1.e-6f)return 3;
    if(mix_gain(.5f,false,8)!=2||mix_gain(.5f,false,6)!=1.5f||mix_gain(2,false,64)!=32||mix_gain(.5f,false,0)!=.5f||mix_gain(2,true,8)!=0)return 4;
    return 0;
}
void sound_mix_reset(const char *key) { @autoreleasepool { [streams removeObjectForKey:[NSString stringWithUTF8String:key]]; } }
static AVAudioEngine *meter;
static NSTimer *meterTimer;
static _Atomic(float) meterTarget;
static float meterLevel;
static _Atomic(int) meterStatus;
static bool requestedMeter;
static NSTimeInterval lastMeterAttempt;
void sound_tray_level(float level, bool show);
static float meter_curve(const float *samples,UInt32 n) {
    float sum=0;
    for(UInt32 i=0;i<n;i++)if(isfinite(samples[i]))sum+=samples[i]*samples[i];
    float rms=sqrtf(sum/(float)n);
    float db=20.f*log10f(fmaxf(rms,1.e-5f));
    return powf(fmaxf(0,fminf(1,(db+50.f)/50.f)),.6f);
}
static float meter_step(float old,float target) {
    float next=fmaxf(0,fminf(1,old+(target-old)*(target>old?.30f:.08f)));
    return next<.01f?0:next;
}
int sound_meter_test(void) {
    const float quiet[]={.01f,-.01f}, invalid[]={NAN,INFINITY}, mixed[]={.01f,NAN}, full[]={1,-1};
    if(fabsf(meter_curve(quiet,2)-.3807308f)>1.e-6f||meter_curve(invalid,2)!=0||meter_curve(full,2)!=1)return 1;
    if(fabsf(meter_curve(mixed,2)-.3071094f)>1.e-6f)return 2;
    if(fabsf(meter_step(.0f,1.f)-.30f)>1.e-6f||fabsf(meter_step(1.f,.0f)-.92f)>1.e-6f||meter_step(.010f,0)!=0)return 3;
    return 0;
}
static int meter_start(void) {
    @try {
        AVAudioEngine *engine=[AVAudioEngine new]; AVAudioInputNode *node=engine.inputNode;
        AVAudioFormat *format=[node outputFormatForBus:0]; if(!format.sampleRate||!format.channelCount)return -50;
        [node installTapOnBus:0 bufferSize:1024 format:format block:^(AVAudioPCMBuffer *b,AVAudioTime *t){
            if(!b.floatChannelData || !b.frameLength)return;
            atomic_store_explicit(&meterTarget,meter_curve(b.floatChannelData[0],b.frameLength),memory_order_relaxed);
        }];
        NSError *e=nil; if(![engine startAndReturnError:&e]){[node removeTapOnBus:0];return e?(int)e.code:-50;}
        meter=engine;
        meterTimer = [NSTimer timerWithTimeInterval:1.0/60.0 repeats:YES block:^(NSTimer *timer) {
            meterLevel = meter_step(meterLevel, atomic_load_explicit(&meterTarget, memory_order_relaxed));
            sound_tray_level(meterLevel, true);
        }];
        [NSRunLoop.mainRunLoop addTimer:meterTimer forMode:NSRunLoopCommonModes];
        return 0;
    } @catch(NSException *e) { return -50; }
}
int sound_meter(bool enabled) { @autoreleasepool {
    requestedMeter=enabled;
    if(!enabled){[meterTimer invalidate];meterTimer=nil;if(meter){[meter.inputNode removeTapOnBus:0];[meter stop];meter=nil;}meterLevel=0;atomic_store(&meterTarget,0);atomic_store(&meterStatus,0);sound_tray_level(0,false);return 0;}
    if(meter)return 0;
    lastMeterAttempt = NSProcessInfo.processInfo.systemUptime;
    sound_tray_level(0, true);
    AVAuthorizationStatus s=[AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeAudio];
    if(s==AVAuthorizationStatusAuthorized){int r=meter_start();int status=r==0?0:-2;atomic_store(&meterStatus,status);return status;}
    if(s==AVAuthorizationStatusNotDetermined){atomic_store(&meterStatus,1);[AVCaptureDevice requestAccessForMediaType:AVMediaTypeAudio completionHandler:^(BOOL ok){dispatch_async(dispatch_get_main_queue(),^{if(requestedMeter){atomic_store(&meterStatus,ok?(meter_start()==0?0:-2):-1);if(uiWake)uiWake();}});}];return 1;}
    atomic_store(&meterStatus,-1);return -1;
} }
void sound_meter_refresh(void) { @autoreleasepool {
    if (requestedMeter && meter && !meter.isRunning) {
        sound_meter(false);
        sound_meter(true);
        return;
    }
    if (requestedMeter && !meter && atomic_load(&meterStatus) < 0 &&
        NSProcessInfo.processInfo.systemUptime - lastMeterAttempt >= 5) {
        lastMeterAttempt = NSProcessInfo.processInfo.systemUptime;
        if ([AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeAudio] == AVAuthorizationStatusAuthorized) {
            sound_meter(true);
        }
    }
} }
float sound_meter_level(void){return meterLevel;}
int sound_meter_status(void){return atomic_load(&meterStatus);}
void sound_shutdown(void){sound_watch_devices(false,NULL);[streams removeAllObjects];sound_meter(false);}

static NSStatusItem *statusItem;
static __weak NSWindow *panel;
static NSString *const appTitle = @"Звуковой пульт";
@interface APRMenu : NSObject
- (void)toggle:(id)sender;
@end
static APRMenu *menuTarget;
@implementation APRMenu
- (void)toggle:(id)sender {
    if(!panel)return;
    if(panel.isVisible && panel.isKeyWindow){[panel orderOut:nil];if(uiWake)uiWake();return;}
    NSWindow *button=statusItem.button.window;
    NSScreen *screen=button.screen ?: NSScreen.mainScreen;
    NSRect w=panel.frame, area=screen.visibleFrame, b=button.frame;
    CGFloat x=MIN(NSMaxX(area)-w.size.width,MAX(NSMinX(area),NSMidX(b)-w.size.width/2));
    [panel setFrameTopLeftPoint:NSMakePoint(x,NSMaxY(area))];
    if (@available(macOS 14, *)) [NSApp activate];
    else [NSApp activateIgnoringOtherApps:YES];
    [panel makeKeyAndOrderFront:nil];
    if (uiWake) uiWake();
}
@end
bool sound_tray_install(void){ @autoreleasepool {
    if(statusItem)return true;
    for(NSWindow *w in NSApp.windows) if(w.isVisible && w.contentView && w.frame.size.width>250){panel=w;break;}
    if(!panel)return false;
    statusItem=[NSStatusBar.systemStatusBar statusItemWithLength:NSVariableStatusItemLength];
    menuTarget=[APRMenu new]; statusItem.button.target=menuTarget; statusItem.button.action=@selector(toggle:);
    statusItem.button.image=[NSImage imageWithSystemSymbolName:@"speaker.wave.2" accessibilityDescription:appTitle];
    statusItem.button.toolTip=appTitle;
    sound_tray_level(meterLevel, requestedMeter);
    return true;
} }
bool sound_tray_visible(void) { return !panel || panel.isVisible; }
void sound_tray_hide(void){[panel orderOut:nil];if(uiWake)uiWake();}
void sound_tray_level(float level,bool show) { @autoreleasepool {
    if(!statusItem)return;
    static int prev=-2;int index=show?(level>.65?3:level>.3?2:level>.06?1:0):-1;if(index==prev)return;prev=index;
    NSString *name=show?(@[@"mic",@"waveform",@"waveform",@"waveform.circle.fill"][index]):@"speaker.wave.2";
    statusItem.button.image=[NSImage imageWithSystemSymbolName:name accessibilityDescription:appTitle];
} }
int sound_login(bool enable) { @autoreleasepool {
    if(@available(macOS 13,*)){if(![NSBundle.mainBundle.bundlePath.pathExtension isEqual:@"app"])return -2;
        NSError *e=nil;BOOL ok=enable?[SMAppService.mainAppService registerAndReturnError:&e]:[SMAppService.mainAppService unregisterAndReturnError:&e];return ok?0:e?(int)e.code:-1;
    }return -2;
} }
bool sound_login_enabled(void){if(@available(macOS 13,*))return SMAppService.mainAppService.status==SMAppServiceStatusEnabled;return false;}
