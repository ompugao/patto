// How each kind of embedded link is resolved. The /api/* routes are served by
// patto-preview, which proxies the providers' oEmbed endpoints.

export interface OEmbedService {
    name: string;
    load: (url: string) => Promise<string>;
    containerClass: string;
}

function oEmbedLoader(endpoint: string, name: string) {
    return async (url: string): Promise<string> => {
        const response = await fetch(`${endpoint}?url=${encodeURIComponent(url)}`);
        if (!response.ok) {
            throw new Error(`Failed to fetch ${name} embed`);
        }
        const data = await response.json();
        if (!data.html) {
            throw new Error('No embed HTML received');
        }
        return data.html as string;
    };
}

export const SPEAKER_DECK: OEmbedService = {
    name: 'SpeakerDeck',
    load: oEmbedLoader('/api/speakerdeck-embed', 'SpeakerDeck'),
    containerClass: 'w-full max-w-2xl my-4 rounded-lg overflow-hidden shadow-lg border border-slate-200 bg-white relative',
};

export const SLIDE_SHARE: OEmbedService = {
    name: 'SlideShare',
    load: oEmbedLoader('/api/slideshare-embed', 'SlideShare'),
    containerClass: 'w-full max-w-2xl my-4 rounded-lg overflow-hidden relative',
};

export const loadTweetHtml = oEmbedLoader('/api/twitter-embed', 'Twitter');

export interface GooglePhotosMedia {
    thumbnail_url: string;
    video_url: string | null;
    title: string | null;
}

// Lookups cost the server a round trip to Google, so share them across every
// mount (virtual scrolling, the hidden print copy, AST updates).
const mediaCache = new Map<string, Promise<GooglePhotosMedia>>();

export function loadGooglePhotosMedia(url: string): Promise<GooglePhotosMedia> {
    let pending = mediaCache.get(url);
    if (!pending) {
        pending = fetch(`/api/google-photos-embed?url=${encodeURIComponent(url)}`).then(async (response) => {
            const data = await response.json();
            if (!response.ok) {
                throw new Error(data.error || 'Failed to fetch Google Photos preview');
            }
            return data as GooglePhotosMedia;
        });
        // Let a failed lookup be retried the next time the block mounts.
        pending.catch(() => mediaCache.delete(url));
        mediaCache.set(url, pending);
    }
    return pending;
}

export function isGooglePhotosLink(link: string): boolean {
    return link.includes('photos.app.goo.gl') || link.includes('photos.google.com') || link.includes('goo.gl/photos');
}

export interface SynologyPhotosMedia {
    thumbnail_url: string;
    is_video: boolean;
    title: string | null;
}

const synologyCache = new Map<string, Promise<SynologyPhotosMedia>>();

export function loadSynologyPhotosMedia(url: string): Promise<SynologyPhotosMedia> {
    let pending = synologyCache.get(url);
    if (!pending) {
        pending = fetch(`/api/synology-photos-embed?url=${encodeURIComponent(url)}`).then(async (response) => {
            const data = await response.json();
            if (!response.ok) {
                throw new Error(data.error || 'Failed to fetch Synology Photos preview');
            }
            return data as SynologyPhotosMedia;
        });
        pending.catch(() => synologyCache.delete(url));
        synologyCache.set(url, pending);
    }
    return pending;
}

const SYNOLOGY_PUBLIC_SHARE_RE = /^(\/photo)?\/mo\/sharing\/[A-Za-z0-9_-]{4,64}\/?$/;

export function isSynologyPhotosLink(link: string): boolean {
    try {
        const u = new URL(link);
        if (u.protocol !== 'http:' && u.protocol !== 'https:') return false;
        if (SYNOLOGY_PUBLIC_SHARE_RE.test(u.pathname)) return true;
        if (!u.hash) return false;
        const fragPath = u.hash.slice(1).split('?')[0];
        const segments = fragPath.split('/').filter(Boolean);
        if (segments.length < 2) return false;
        const space = segments[0];
        if (space !== 'personal_space' && space !== 'shared_space' && space !== 'album') {
            return false;
        }
        for (let i = 0; i + 1 < segments.length; i++) {
            const marker = segments[i];
            if ((marker === 'item' || marker === 'album' || marker === 'folder') && /^\d+$/.test(segments[i + 1])) {
                return true;
            }
        }
        return false;
    } catch {
        return false;
    }
}

const TWITTER_HOSTS = new Set(['twitter.com', 'www.twitter.com', 'mobile.twitter.com', 'x.com', 'www.x.com']);

// Matched on the host rather than as a substring: 'x.com' is the tail of
// 'dropbox.com', 'wix.com' and many others.
export function isTwitterLink(link: string): boolean {
    try {
        return TWITTER_HOSTS.has(new URL(link).hostname);
    } catch {
        return false;
    }
}

export function isYoutubeLink(link: string): boolean {
    return link.includes('youtube.com') || link.includes('youtu.be');
}

/** The iframe URL for a YouTube watch/share link; other links pass through. */
export function iframeEmbedUrl(link: string): string {
    if (!isYoutubeLink(link) || link.includes('embed')) return link;
    try {
        const url = new URL(link);
        const videoId = url.searchParams.get('v') || url.pathname.split('/').pop();
        return videoId ? `https://www.youtube.com/embed/${videoId}` : link;
    } catch {
        return link;
    }
}

/** Local PDFs are served by the preview server; absolute URLs are framed as-is. */
export function pdfSrc(link: string): string {
    return link.includes('://') ? link : `/api/files/${link}`;
}
