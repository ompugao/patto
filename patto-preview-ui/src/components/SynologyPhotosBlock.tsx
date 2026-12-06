import { useState } from 'react';
import { Play, Image as ImageIcon } from 'lucide-react';
import { loadSynologyPhotosMedia } from '../embeds';
import { useEmbedData } from '../hooks/useEmbedData';
import { useNearViewport } from '../hooks/useNearViewport';

interface SynologyPhotosBlockProps {
    url: string;
    title: string | null;
}

export default function SynologyPhotosBlock({ url, title }: SynologyPhotosBlockProps) {
    const [containerRef, nearViewport] = useNearViewport<HTMLDivElement>();
    const { loading, data: media, error } = useEmbedData(url, loadSynologyPhotosMedia, nearViewport);
    const [thumbnailFailed, setThumbnailFailed] = useState(false);

    if (loading) {
        return (
            <div ref={containerRef} className="w-full max-w-2xl bg-slate-50 flex items-center justify-center border border-slate-200 rounded-lg p-8 my-4 text-slate-500 shadow-sm animate-pulse aspect-video">
                <a href={url} target="_blank" rel="noopener noreferrer" className="hover:underline">
                    {title || 'Synology Photos'}
                </a>
            </div>
        );
    }

    if (error || !media || thumbnailFailed) {
        return (
            <a
                href={url}
                target="_blank"
                rel="noopener noreferrer"
                title={error ?? undefined}
                className="w-full max-w-2xl my-4 flex items-center gap-3 rounded-lg border border-slate-200 bg-slate-50 px-4 py-3 text-sm text-blue-600 hover:underline shadow-sm"
            >
                <ImageIcon size={18} className="shrink-0 text-slate-400" />
                <span className="truncate">{title || media?.title || url}</span>
            </a>
        );
    }

    const label = title || media.title || 'Synology Photos';
    return (
        <div
            className="w-full max-w-2xl aspect-video bg-slate-800 rounded-lg flex flex-col items-center justify-center cursor-pointer hover:bg-slate-700 transition my-4 shadow-md group relative overflow-hidden"
            onClick={() => window.open(url, '_blank', 'noopener,noreferrer')}
        >
            <img
                src={media.thumbnail_url}
                referrerPolicy="no-referrer"
                onError={() => setThumbnailFailed(true)}
                alt={label}
                className="absolute inset-0 w-full h-full object-contain"
            />
            <div className="relative z-10 flex flex-col items-center">
                <div className="bg-black/60 text-white rounded-full p-4 mb-2 group-hover:bg-black/80 transition shadow-lg">
                    {media.is_video ? <Play size={32} className="ml-1" /> : <ImageIcon size={32} />}
                </div>
                <span className="text-white font-medium bg-black/50 rounded px-2">{label}</span>
            </div>
        </div>
    );
}
