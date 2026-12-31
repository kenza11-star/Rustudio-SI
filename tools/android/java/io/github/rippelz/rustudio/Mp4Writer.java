package io.github.rippelz.rustudio;

import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.media.Image;
import android.media.MediaCodec;
import android.media.MediaCodecInfo;
import android.media.MediaFormat;
import android.media.MediaMuxer;
import android.util.Log;

import java.io.File;
import java.nio.ByteBuffer;
import java.util.Arrays;

/** Turns a folder of numbered PNG frames into an H.264 MP4 (no sound). */
final class Mp4Writer {
    private static final String TAG = "Mp4Writer";

    /** Returns "ok", or what went wrong. */
    static String encode(String framesDir, String outPath, int fps) {
        File[] frames = new File(framesDir).listFiles((d, name) -> name.endsWith(".png"));
        if (frames == null || frames.length == 0) {
            return "No frames to encode.";
        }
        Arrays.sort(frames);
        MediaCodec codec = null;
        MediaMuxer muxer = null;
        try {
            BitmapFactory.Options size = new BitmapFactory.Options();
            size.inJustDecodeBounds = true;
            BitmapFactory.decodeFile(frames[0].getPath(), size);
            // H.264 4:2:0 needs even sides.
            int w = size.outWidth & ~1;
            int h = size.outHeight & ~1;
            if (w < 2 || h < 2) {
                return "The frames are too small.";
            }

            MediaFormat format = MediaFormat.createVideoFormat(MediaFormat.MIMETYPE_VIDEO_AVC, w, h);
            format.setInteger(MediaFormat.KEY_COLOR_FORMAT, MediaCodecInfo.CodecCapabilities.COLOR_FormatYUV420Flexible);
            format.setInteger(MediaFormat.KEY_BIT_RATE, (int) Math.max(2_000_000L, Math.min(16_000_000L, (long) w * h * fps / 4)));
            format.setInteger(MediaFormat.KEY_FRAME_RATE, fps);
            format.setInteger(MediaFormat.KEY_I_FRAME_INTERVAL, 1);
            format.setInteger(MediaFormat.KEY_COLOR_STANDARD, MediaFormat.COLOR_STANDARD_BT601_NTSC);
            format.setInteger(MediaFormat.KEY_COLOR_RANGE, MediaFormat.COLOR_RANGE_LIMITED);
            codec = MediaCodec.createEncoderByType(MediaFormat.MIMETYPE_VIDEO_AVC);
            codec.configure(format, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE);
            codec.start();
            muxer = new MediaMuxer(outPath, MediaMuxer.OutputFormat.MUXER_OUTPUT_MPEG_4);

            MediaCodec.BufferInfo info = new MediaCodec.BufferInfo();
            int[] pixels = new int[w * h];
            int next = 0;
            int track = -1;
            boolean inputDone = false;
            long lastProgress = System.nanoTime();
            while (true) {
                if (!inputDone) {
                    int in = codec.dequeueInputBuffer(10_000);
                    if (in >= 0) {
                        long time = next * 1_000_000L / fps;
                        if (next < frames.length) {
                            Bitmap bitmap = BitmapFactory.decodeFile(frames[next].getPath());
                            if (bitmap == null || bitmap.getWidth() < w || bitmap.getHeight() < h) {
                                return "Could not read frame " + (next + 1) + ".";
                            }
                            bitmap.getPixels(pixels, 0, w, 0, 0, w, h);
                            bitmap.recycle();
                            Image image = codec.getInputImage(in);
                            if (image == null) {
                                return "This phone's video encoder gave no input picture.";
                            }
                            fill(image, pixels, w, h);
                            codec.queueInputBuffer(in, 0, w * h * 3 / 2, time, 0);
                            next++;
                        } else {
                            codec.queueInputBuffer(in, 0, 0, time, MediaCodec.BUFFER_FLAG_END_OF_STREAM);
                            inputDone = true;
                        }
                        lastProgress = System.nanoTime();
                    }
                }
                int out = codec.dequeueOutputBuffer(info, 10_000);
                if (out == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED) {
                    track = muxer.addTrack(codec.getOutputFormat());
                    muxer.start();
                    lastProgress = System.nanoTime();
                } else if (out >= 0) {
                    boolean config = (info.flags & MediaCodec.BUFFER_FLAG_CODEC_CONFIG) != 0;
                    if (!config && info.size > 0) {
                        if (track < 0) {
                            return "The video encoder sent data before its format.";
                        }
                        ByteBuffer data = codec.getOutputBuffer(out);
                        data.position(info.offset);
                        data.limit(info.offset + info.size);
                        muxer.writeSampleData(track, data, info);
                    }
                    codec.releaseOutputBuffer(out, false);
                    lastProgress = System.nanoTime();
                    if ((info.flags & MediaCodec.BUFFER_FLAG_END_OF_STREAM) != 0) {
                        break;
                    }
                }
                if (System.nanoTime() - lastProgress > 10_000_000_000L) {
                    return "The video encoder stopped responding.";
                }
            }
            if (track < 0) {
                return "The video encoder produced nothing.";
            }
            // stop() writes the file's index; a failure here means a broken file.
            muxer.stop();
            return "ok";
        } catch (Exception e) {
            Log.w(TAG, "encode failed", e);
            return "MP4 encoding failed: " + e.getMessage();
        } finally {
            if (codec != null) {
                codec.release();
            }
            if (muxer != null) {
                muxer.release();
            }
        }
    }

    /** ARGB pixels to BT.601 limited-range YUV, honouring the encoder's strides. */
    private static void fill(Image image, int[] pixels, int w, int h) {
        Image.Plane[] planes = image.getPlanes();
        ByteBuffer y = planes[0].getBuffer();
        ByteBuffer u = planes[1].getBuffer();
        ByteBuffer v = planes[2].getBuffer();
        for (int row = 0; row < h; row++) {
            for (int col = 0; col < w; col++) {
                int p = pixels[row * w + col];
                int r = (p >> 16) & 255;
                int g = (p >> 8) & 255;
                int b = p & 255;
                y.put(row * planes[0].getRowStride() + col * planes[0].getPixelStride(),
                        (byte) (((66 * r + 129 * g + 25 * b + 128) >> 8) + 16));
                if ((row & 1) == 0 && (col & 1) == 0) {
                    u.put((row / 2) * planes[1].getRowStride() + (col / 2) * planes[1].getPixelStride(),
                            (byte) (((-38 * r - 74 * g + 112 * b + 128) >> 8) + 128));
                    v.put((row / 2) * planes[2].getRowStride() + (col / 2) * planes[2].getPixelStride(),
                            (byte) (((112 * r - 94 * g - 18 * b + 128) >> 8) + 128));
                }
            }
        }
    }

    private Mp4Writer() {}
}
