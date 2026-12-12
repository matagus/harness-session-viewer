// KVO bridge for the macOS universal-access preferences (Reduce motion,
// Increase contrast). GTK's macOS settings backend does not expose them,
// so the Rust side (src/appearance.rs) installs this observer and re-reads
// the values with `defaults` whenever they change. Compiled by build.rs on
// macOS only; the callback always runs on the main thread, which is where
// GTK lives.
// NSUserDefaultsController lives in AppKit, not Foundation. Linking the
// framework is fine for a CLI-style binary: nothing here starts an NSApp.
#import <AppKit/AppKit.h>

@interface HSVAccessibilityObserver : NSObject
@property(nonatomic, copy) void (^block)(void);
@end

@implementation HSVAccessibilityObserver
- (void)observeValueForKeyPath:(NSString *)keyPath
                      ofObject:(id)object
                        change:(NSDictionary *)change
                       context:(void *)context {
  self.block();
}
@end

void rappel_observe_accessibility(void (*callback)(void *), void *data) {
  static HSVAccessibilityObserver *observer;
  static dispatch_once_t once;
  dispatch_once(&once, ^{
    observer = [HSVAccessibilityObserver new];
    observer.block = ^{
      callback(data);
    };
    NSUserDefaultsController *controller =
        [NSUserDefaultsController sharedUserDefaultsController];
    // The controller mirrors its defaults into KVO-compliant `values.*`
    // key paths, so System Settings toggles arrive without polling.
    [controller addObserver:observer
                 forKeyPath:@"values.reduceMotion"
                    options:0
                    context:NULL];
    [controller addObserver:observer
                 forKeyPath:@"values.increaseContrast"
                    options:0
                    context:NULL];
  });
}
