// Loads BierWaveAudio.driver the way the audio server does (CFPlugIn, factory, QueryInterface, Initialize) and
// checks its devices, streams and loopback, so the driver can be tested without coreaudiod.
// Build: clang -framework CoreFoundation -framework CoreAudio harness.c -o harness; run: harness /path/X.driver
#include <CoreAudio/AudioServerPlugIn.h>
#include <CoreFoundation/CoreFoundation.h>
#include <stdio.h>
#include <string.h>

static AudioServerPlugInDriverRef drv;
static UInt32 fc(const char *s) { return ((UInt32)s[0] << 24) | ((UInt32)s[1] << 16) | ((UInt32)s[2] << 8) | (UInt32)s[3]; }
static OSStatus get(AudioObjectID o, const char *sel, const char *scope, void *out, UInt32 *size) {
    AudioObjectPropertyAddress a = { fc(sel), fc(scope), 0 };
    UInt32 need = 0;
    OSStatus s = (*drv)->GetPropertyDataSize(drv, o, 0, &a, 0, NULL, &need);
    if (s) return s;
    if (need > *size) need = *size;
    return (*drv)->GetPropertyData(drv, o, 0, &a, 0, NULL, need, size, out);
}
static void str(AudioObjectID o, const char *sel, char *buf) {
    CFStringRef s = NULL; UInt32 size = sizeof(s);
    OSStatus e = get(o, sel, "glob", &s, &size);
    if (e || !s) { sprintf(buf, "error %d", (int)e); return; }
    CFStringGetCString(s, buf, 200, kCFStringEncodingUTF8); CFRelease(s);
}
int main(int argc, char **argv) {
    if (argc < 2) return 2;
    CFURLRef url = CFURLCreateFromFileSystemRepresentation(NULL, (const UInt8 *)argv[1], strlen(argv[1]), true);
    CFPlugInRef plugin = CFPlugInCreate(NULL, url);
    if (!plugin) { puts("FAIL CFPlugInCreate"); return 1; }
    CFArrayRef f = CFPlugInFindFactoriesForPlugInTypeInPlugIn(kAudioServerPlugInTypeUUID, plugin);
    if (!f || CFArrayGetCount(f) == 0) { puts("FAIL no factory"); return 1; }
    void *raw = CFPlugInInstanceCreate(NULL, (CFUUIDRef)CFArrayGetValueAtIndex(f, 0), kAudioServerPlugInTypeUUID);
    if (!raw) { puts("FAIL instance (executable did not load or factory returned NULL)"); return 1; }
    puts("factory + instance ok");
    printf("IOCycleInfo size %zu, mInputTime at %zu, mOutputTime at %zu (driver: 224, 80, 144)\n", sizeof(AudioServerPlugInIOCycleInfo),
           __builtin_offsetof(AudioServerPlugInIOCycleInfo, mInputTime), __builtin_offsetof(AudioServerPlugInIOCycleInfo, mOutputTime));
    IUnknownVTbl **unk = (IUnknownVTbl **)raw;
    void *out = NULL;
    HRESULT hr = (*unk)->QueryInterface(unk, CFUUIDGetUUIDBytes(kAudioServerPlugInDriverInterfaceUUID), &out);
    if (hr || !out) { printf("FAIL QueryInterface %d\n", (int)hr); return 1; }
    drv = (AudioServerPlugInDriverRef)out;
    printf("query interface ok; initialize %d\n", (int)(*drv)->Initialize(drv, NULL));
    UInt32 cls = 0, size = 4; get(kAudioObjectPlugInObject, "clas", "glob", &cls, &size);
    printf("plugin class %.4s\n", (char[]){cls >> 24, cls >> 16, cls >> 8, cls, 0});
    AudioObjectID devs[8]; size = sizeof(devs);
    OSStatus e = get(kAudioObjectPlugInObject, "dev#", "glob", devs, &size);
    int n = e ? 0 : size / 4;
    printf("devices (%d): err %d\n", n, (int)e);
    int fails = 0;
    for (int i = 0; i < n; i++) {
        AudioObjectID d = devs[i]; char name[256], uid[256]; str(d, "lnam", name); str(d, "uid ", uid);
        Float64 rate = 0; size = 8; get(d, "nsrt", "glob", &rate, &size);
        AudioObjectID ins[4], outs[4]; UInt32 si = sizeof(ins), so = sizeof(outs);
        get(d, "stm#", "inpt", ins, &si); get(d, "stm#", "outp", outs, &so);
        printf(" device %u '%s' uid=%s rate=%.0f in=%u out=%u\n", d, name, uid, rate, si / 4, so / 4);
        AudioStreamBasicDescription fmt; size = sizeof(fmt); get(ins[0], "sfmt", "glob", &fmt, &size);
        printf("  format rate=%.0f ch=%u bits=%u flags=%u\n", fmt.mSampleRate, fmt.mChannelsPerFrame, fmt.mBitsPerChannel, fmt.mFormatFlags);
        printf("  startIO %d\n", (int)(*drv)->StartIO(drv, d, 1));
        Float64 st; UInt64 ht, seed; printf("  zero ts %d host>0 %d\n", (int)(*drv)->GetZeroTimeStamp(drv, d, 1, &st, &ht, &seed), ht > 0);
        Boolean w = 0, ip = 0; (*drv)->WillDoIOOperation(drv, d, 1, kAudioServerPlugInIOOperationWriteMix, &w, &ip);
        float buf[1024], back[1024]; for (int k = 0; k < 1024; k++) { buf[k] = (k % 100) / 200.0f; back[k] = 0; }
        AudioServerPlugInIOCycleInfo info; memset(&info, 0, sizeof(info)); info.mOutputTime.mSampleTime = 4096; info.mInputTime.mSampleTime = 4096;
        OSStatus sw = (*drv)->DoIOOperation(drv, d, outs[0], 1, kAudioServerPlugInIOOperationWriteMix, 512, &info, buf, NULL);
        OSStatus sr = (*drv)->DoIOOperation(drv, d, ins[0], 1, kAudioServerPlugInIOOperationReadInput, 512, &info, back, NULL);
        int match = memcmp(buf, back, sizeof(buf)) == 0;
        printf("  will write %d; loopback write %d read %d match %d; stopIO %d\n", w, (int)sw, (int)sr, match, (int)(*drv)->StopIO(drv, d, 1));
        if (!match || sw || sr) fails++;
    }
    printf(n == 2 && !fails ? "PASS\n" : "FAIL\n");
    return n == 2 && !fails ? 0 : 1;
}
