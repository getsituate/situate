#import <UIKit/UIKit.h>
#import <WebKit/WebKit.h>

#if __IPHONE_OS_VERSION_MAX_ALLOWED >= 270100
API_AVAILABLE(ios(27.1))
@interface SituateDisplayObserver : UIView
@property(nonatomic, copy) NSString *lastLayout;
@end

@implementation SituateDisplayObserver
- (NSString *)topBar {
    UIWindow *window = self.window;
    if (self.bounds.size.width <= self.bounds.size.height) return @"";

    // UIKit places a custom bar beside the status items even when it reports no
    // separate occlusion for them. The extent is the workspace tab row height.
    const CGFloat extent = 56;
    UIViewLayoutRegion *region = [UIViewLayoutRegion layoutRegionForBarOnEdge:UIRectEdgeTop extent:extent];
    UIEdgeInsets insets = [window edgeInsetsForLayoutRegion:region];
    CGRect bar = CGRectMake(insets.left, insets.top,
        window.bounds.size.width - insets.left - insets.right, extent);
    bar = [self convertRect:bar fromView:window];
    CGFloat left = MAX(0, CGRectGetMinX(bar));
    CGFloat right = MIN(self.bounds.size.width, CGRectGetMaxX(bar));
    CGFloat top = MAX(0, CGRectGetMinY(bar));

    // The camera can occupy the interior of the bar independently of the clock.
    CGFloat bottom = MAX(top + extent, self.safeAreaInsets.top);
    for (UIViewReservedRegion *item in [self reservedRegionsOfKind:UIViewReservedRegionKind.occlusionRegionKind]) {
        CGRect frame = item.frame;
        if (CGRectGetMinY(frame) >= bottom || CGRectGetMaxY(frame) <= top) continue;
        if (CGRectGetMinX(frame) <= left) left = MAX(left, CGRectGetMaxX(frame));
        else if (CGRectGetMaxX(frame) >= right) right = MIN(right, CGRectGetMinX(frame));
        else return @"";
    }
    if (right <= left) return @"";
    return [NSString stringWithFormat:@"%@:%@:%@:%@", @(self.bounds.size.width), @(left), @(right), @(top)];
}

- (void)layoutSubviews {
    [super layoutSubviews];
    WKWebView *webView = (WKWebView *)self.superview;
    if (!self.window || !webView) return;

    // UIKit tracks this query during layout, including pose changes that don't resize the view.
    UIViewReservedRegion *region = [self reservedRegionsOfKind:UIViewReservedRegionKind.divisionRegionKind
        options:UIViewReservedRegionQueryOptionsIncludeInactive].firstObject;
    NSString *division = region ? @"flat" : @"";
    if (region.isActive) {
        CGRect frame = region.frame;
        BOOL vertical = frame.size.height > frame.size.width;
        division = [NSString stringWithFormat:@"%@:%@:%@", vertical ? @"x" : @"y",
            @(vertical ? CGRectGetMinX(frame) : CGRectGetMinY(frame)),
            @(vertical ? CGRectGetMaxX(frame) : CGRectGetMaxY(frame))];
    }
    NSString *bar = region ? [self topBar] : @"";
    NSString *script = [NSString stringWithFormat:
        @"document.documentElement.dataset.displayDivision='%@';"
         "document.documentElement.dataset.displayBar='%@'", division, bar];
    if ([script isEqualToString:self.lastLayout]) return;
    self.lastLayout = script;
    [webView evaluateJavaScript:script completionHandler:nil];
}
@end
#endif

void situate_observe_display(WKWebView *webView) {
#if __IPHONE_OS_VERSION_MAX_ALLOWED >= 270100
    if (@available(iOS 27.1, *)) {
        for (UIView *view in webView.subviews) {
            if ([view isKindOfClass:SituateDisplayObserver.class]) {
                ((SituateDisplayObserver *)view).lastLayout = nil;
                [view setNeedsLayout];
                return;
            }
        }
        SituateDisplayObserver *observer = [[SituateDisplayObserver alloc] initWithFrame:webView.bounds];
        observer.userInteractionEnabled = NO;
        observer.accessibilityElementsHidden = YES;
        observer.autoresizingMask = UIViewAutoresizingFlexibleWidth | UIViewAutoresizingFlexibleHeight;
        [webView addSubview:observer];
    }
#endif
}
