import { normalizeContext, type Api, type ImageModel, type Model, type ProviderImages, type ProviderStreams } from "@earendil-works/pi-ai";
import { type Static, Type } from "typebox";
import { Value } from "typebox/value";

// The same Codex model routes both operations. Pi keys models by type and ID.
export function imageModel(chat: Model<Api>): ImageModel<"fumo-codex-images"> {
  const { id, name, provider, baseUrl, headers, input, cost } = chat;
  return { id, name, provider, baseUrl, headers, input, cost, type: "image", api: "fumo-codex-images", output: ["image"] };
}

const ImageCall = Type.Object({
  type: Type.Literal("image_generation_call"),
  result: Type.String({ minLength: 1 }),
  output_format: Type.Optional(Type.Union([Type.Literal("png"), Type.Literal("jpeg"), Type.Literal("webp")])),
});
const ItemDone = Type.Object({ type: Type.Literal("response.output_item.done"), item: ImageCall });
const Completed = Type.Object({ type: Type.Literal("response.completed"), response: Type.Object({ output: Type.Array(Type.Unknown()) }) });

export function codexImages(responses: ProviderStreams, findChat: (id: string) => Model<Api> | undefined): ProviderImages {
  return {
    async generateImages(model, context, options) {
      const { id, api, provider } = model;
      const result = { api, provider, model: id, timestamp: Date.now() };
      const chat = findChat(id);
      if (!chat) return { ...result, output: [], stopReason: "error", errorMessage: "Refresh Fumo models before generating images." };

      const calls: Static<typeof ImageCall>[] = [];
      const transcript = normalizeContext({ messages: [{ role: "user", content: context.input, timestamp: result.timestamp }] });
      const response = await responses.stream({ ...chat, baseUrl: model.baseUrl, headers: model.headers }, transcript, {
        ...options,
        maxRetries: 0,
        samplingParams: {
          instructions: "Generate the requested image using the image generation tool.",
          tools: [{ type: "image_generation", output_format: "png" }],
          tool_choice: { type: "image_generation" },
        },
        onPayload: (payload) => options?.onPayload?.(payload, model),
        onResponse: (response) => options?.onResponse?.(response, model),
        onProviderStreamEvent(event) {
          if (Value.Check(ItemDone, event)) calls.push(event.item);
          // Some streams only include results in the terminal snapshot.
          if (!calls.length && Value.Check(Completed, event)) {
            for (const item of event.response.output) if (Value.Check(ImageCall, item)) calls.push(item);
          }
        },
      }).result();
      const metadata = { ...result, responseId: response.responseId, usage: response.usage };
      if (response.stopReason !== "stop" || !calls.length) {
        return {
          ...metadata, output: [], stopReason: response.stopReason === "aborted" ? "aborted" : "error",
          errorMessage: response.errorMessage ?? "Codex did not return a completed image.",
        };
      }
      return {
        ...metadata, stopReason: "stop",
        output: calls.map((call) => ({ type: "image", data: call.result, mimeType: `image/${call.output_format ?? "png"}` })),
      };
    },
  };
}
