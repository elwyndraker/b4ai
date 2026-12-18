// www.b4ai.xyz: sends every request to the same path on b4ai.xyz.
export default {
	fetch(request) {
		const url = new URL(request.url);
		url.hostname = 'b4ai.xyz';
		return Response.redirect(url.toString(), 301);
	},
};
